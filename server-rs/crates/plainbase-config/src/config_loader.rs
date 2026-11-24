//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ConfigLoader.kt`.

use std::cell::Cell;
use std::fmt;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::thread;

use indexmap::IndexMap;
use toml_edit::{Document, Item, Table, Value};
use toml_parser::decoder::Encoding;
use toml_parser::parser::{EventReceiver, RecursionGuard, ValidateWhitespace, parse_document};
use toml_parser::{ErrorSink, ParseError, Source, Span};

use crate::config_boot_inspector::path_text;
use crate::{
    ConfigDecoder, ConfigInputCatalog, ConfigSources, DecodedConfiguration, DecoderInputError,
    InputSource, InputVerification, ManagedRootsFile, PlainbaseConfig, ResolvedStatePaths,
    StatePathSource, StatePathsError, resolve_state_paths,
};

const OPERATOR_FILE: &str = "plainbase.toml";
const LEGACY_OPERATOR_FILE: &str = "plainbase.conf";
const CANDIDATE_ORIGIN: &str = "<candidate roots>";

/// Actionable refusal when the launch directory may contain state outside the implicit HOME selection.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct LegacyStateError {
    message: String,
}

/// Failures while selecting, reading, or decoding installed or candidate configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigLoadError {
    #[error(transparent)]
    Paths(#[from] StatePathsError),
    #[error(transparent)]
    LegacyState(#[from] LegacyStateError),
    #[error("Convert {legacy} to {toml} before starting.", legacy = path_text(legacy), toml = path_text(toml))]
    UnconvertedOperator { legacy: PathBuf, toml: PathBuf },
    #[error("{path} is not a regular file. Restore it or repair the link before starting.", path = path_text(path))]
    NonRegularOperator { path: PathBuf },
    #[error("{path} cannot be read: {source}", path = path_text(path))]
    OperatorRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} cannot be read: {source}", path = path_text(path))]
    OperatorProbe {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Toml(#[from] TomlParseError),
    #[error(transparent)]
    Managed(#[from] ManagedRootsLoadError),
    #[error(transparent)]
    Decode(#[from] DecoderInputError),
}

/// Owns file selection, candidate parsing, and the narrow command error funnel.
#[derive(Debug)]
pub struct ConfigLoader;

impl ConfigLoader {
    /// Decodes environment inputs without probing legacy state or opening any configuration file.
    pub fn observe_from_env(
        env: &IndexMap<String, String>,
        invocation_cwd: &Path,
    ) -> Result<DecodedConfiguration, DecoderInputError> {
        let mut sources = ConfigSources::new(
            empty_tree(OPERATOR_FILE),
            empty_tree(PlainbaseConfig::MANAGED_ROOTS_FILE),
        );
        sources.verification = InputVerification::EnvironmentOnly;
        ConfigDecoder::decode(env, &sources, invocation_cwd)
    }

    /// Returns only the configuration from the environment.
    pub fn from_env(
        env: &IndexMap<String, String>,
        invocation_cwd: &Path,
    ) -> Result<PlainbaseConfig, DecoderInputError> {
        Ok(Self::observe_from_env(env, invocation_cwd)?.config)
    }

    /// Selects the state directory and checks the legacy directory without opening configuration files.
    pub fn data_dir_from(
        env: &IndexMap<String, String>,
        legacy_probe_dir: &Path,
        invocation_cwd: &Path,
    ) -> Result<PathBuf, ConfigLoadError> {
        Ok(Self::observe_state_paths(env, invocation_cwd, legacy_probe_dir)?.data_dir)
    }

    /// Read-only path selection and legacy observation. The selected directory's config is unchecked.
    pub fn observe_state_paths(
        env: &IndexMap<String, String>,
        invocation_cwd: &Path,
        legacy_probe_dir: &Path,
    ) -> Result<ResolvedStatePaths, ConfigLoadError> {
        let selected = resolve_state_paths(env, invocation_cwd)?;
        if selected.source == StatePathSource::HomeEnv {
            inspect_legacy(&legacy_probe_dir.join("data"), &selected.data_dir)?;
        }
        Ok(selected)
    }

    /// Returns only the configuration from the installed files and environment.
    pub fn from_env_and_file(
        env: &IndexMap<String, String>,
        legacy_probe_dir: &Path,
        invocation_cwd: &Path,
    ) -> Result<PlainbaseConfig, ConfigLoadError> {
        Ok(Self::observe_from_env_and_file(env, legacy_probe_dir, invocation_cwd)?.config)
    }

    /// Resolves the installed operator and managed files together with the environment.
    pub fn observe_from_env_and_file(
        env: &IndexMap<String, String>,
        legacy_probe_dir: &Path,
        invocation_cwd: &Path,
    ) -> Result<DecodedConfiguration, ConfigLoadError> {
        from_sources(env, None, legacy_probe_dir, invocation_cwd)
    }

    /// Returns only the configuration from the operator file, candidate roots, and environment.
    pub fn from_env_and_candidate_roots(
        managed_roots_text: Option<&str>,
        env: &IndexMap<String, String>,
        legacy_probe_dir: &Path,
        invocation_cwd: &Path,
    ) -> Result<PlainbaseConfig, ConfigLoadError> {
        Ok(Self::observe_from_env_and_candidate_roots(
            managed_roots_text,
            env,
            legacy_probe_dir,
            invocation_cwd,
        )?
        .config)
    }

    /// Resolves a candidate without looking at the installed managed file or its backups.
    pub fn observe_from_env_and_candidate_roots(
        managed_roots_text: Option<&str>,
        env: &IndexMap<String, String>,
        legacy_probe_dir: &Path,
        invocation_cwd: &Path,
    ) -> Result<DecodedConfiguration, ConfigLoadError> {
        // Candidate syntax must be valid before path selection or any installed file is checked.
        let candidate = parse_candidate(managed_roots_text)?;
        from_sources(env, Some(candidate), legacy_probe_dir, invocation_cwd)
    }

    /// Prints typed configuration refusals to the command's error sink.
    /// Only parser startup failures propagate.
    pub fn load_for_command(
        command: &str,
        err: impl FnOnce(String),
        resolve: impl FnOnce() -> Result<PlainbaseConfig, ConfigLoadError>,
    ) -> Result<Option<PlainbaseConfig>, ConfigLoadError> {
        match resolve() {
            Ok(config) => Ok(Some(config)),
            Err(
                error @ (ConfigLoadError::Paths(_)
                | ConfigLoadError::LegacyState(_)
                | ConfigLoadError::UnconvertedOperator { .. }
                | ConfigLoadError::NonRegularOperator { .. }
                | ConfigLoadError::OperatorRead { .. }
                | ConfigLoadError::OperatorProbe { .. }
                | ConfigLoadError::Toml(
                    TomlParseError::Syntax { .. } | TomlParseError::InvalidUtf8 { .. },
                )
                | ConfigLoadError::Managed(
                    ManagedRootsLoadError::Refused { .. } | ManagedRootsLoadError::Io { .. },
                )
                | ConfigLoadError::Decode(_)),
            ) => {
                err(format!("{command}: {error}"));
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

fn from_sources(
    env: &IndexMap<String, String>,
    managed_override: Option<TomlTree>,
    legacy_probe_dir: &Path,
    invocation_cwd: &Path,
) -> Result<DecodedConfiguration, ConfigLoadError> {
    let data_dir = ConfigLoader::data_dir_from(env, legacy_probe_dir, invocation_cwd)?;
    // Operator syntax takes precedence over recovery of the installed managed roots.
    let operator = load_operator(&data_dir)?;
    let (managed, source) = if let Some(candidate) = managed_override {
        (candidate, InputSource::CandidateRoots)
    } else {
        let installed = load_managed_roots(&data_dir)?;
        for warning in installed.warnings {
            tracing::warn!("{warning}");
        }
        (installed.tree, InputSource::ManagedFile)
    };
    let mut sources = ConfigSources::new(operator, managed);
    sources.managed_source = source;
    Ok(ConfigDecoder::decode(env, &sources, invocation_cwd)?)
}

const LEGACY_MARKERS: &[&str] = &[
    "plainbase.db",
    "plainbase.db-wal",
    "plainbase.db-shm",
    LEGACY_OPERATOR_FILE,
    OPERATOR_FILE,
    PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE,
    PlainbaseConfig::MANAGED_ROOTS_FILE,
    "roots.conf.bak",
    "roots.toml.bak",
    "custom.css",
    "themes",
];

fn inspect_legacy(old: &Path, selected: &Path) -> Result<(), LegacyStateError> {
    let safe = (|| -> io::Result<bool> {
        let Some(entry) = attributes_or_absent(fs::symlink_metadata(old))? else {
            return Ok(true);
        };
        let directory = if entry.is_symlink() {
            let Some(target) = attributes_or_absent(fs::metadata(old))? else {
                return Ok(false);
            };
            target
        } else {
            entry
        };
        if directory.is_dir() {
            for marker in LEGACY_MARKERS {
                // A marker entry counts even if its target is missing. Its content is never opened.
                if attributes_or_absent(fs::symlink_metadata(old.join(marker)))?.is_some() {
                    return Ok(is_same_directory(old, selected));
                }
            }
        }
        Ok(true)
    })();
    match safe {
        Ok(true) => Ok(()),
        failure => {
            let prefix = match failure {
                Err(_error) => "Cannot inspect legacy directory/markers. ",
                _ => "",
            };
            Err(LegacyStateError {
                message: format!(
                    "{prefix}Legacy state at {} cannot be implicitly switched to {}. \
                     Set an explicit absolute DATA_DIR to continue the old instance, or follow the offline migration guide \
                     at https://github.com/luinstra/plainbase/blob/main/docs/operating-plainbase.md#offline-migration-to-the-home-directory.",
                    path_text(old),
                    path_text(selected),
                ),
            })
        }
    }
}

fn is_same_directory(old: &Path, selected: &Path) -> bool {
    // Identity needs metadata from both paths. Equal spellings cannot establish that a target exists.
    let Ok(selected) = fs::metadata(selected) else {
        return false;
    };
    fs::metadata(old).is_ok_and(|old| {
        old.is_dir()
            && selected.is_dir()
            && old.dev() == selected.dev()
            && old.ino() == selected.ino()
    })
}

fn load_operator(data_dir: &Path) -> Result<TomlTree, ConfigLoadError> {
    let toml = data_dir.join(OPERATOR_FILE);
    let legacy = data_dir.join(LEGACY_OPERATOR_FILE);
    let toml_entry = operator_entry(&toml)?;
    if let Some(entry) = &toml_entry
        && !resolves_to_regular_file(&toml, entry)?
    {
        return Err(ConfigLoadError::NonRegularOperator { path: toml });
    }
    let legacy_entry = operator_entry(&legacy)?;
    if toml_entry.is_some() {
        if legacy_entry.is_some() {
            tracing::warn!(
                "Ignoring {} because {} is present.",
                path_text(&legacy),
                path_text(&toml)
            );
        }
        return parse_operator(&toml);
    }
    if let Some(entry) = legacy_entry {
        if !resolves_to_regular_file(&legacy, &entry)? {
            return Err(ConfigLoadError::NonRegularOperator { path: legacy });
        }
        return Err(ConfigLoadError::UnconvertedOperator { legacy, toml });
    }
    Ok(empty_tree(toml))
}

fn operator_entry(path: &Path) -> Result<Option<fs::Metadata>, ConfigLoadError> {
    // A dangling link is an existing operator entry and must not silently fall back to defaults.
    attributes_or_absent(fs::symlink_metadata(path)).map_err(|source| {
        ConfigLoadError::OperatorProbe {
            path: path.to_owned(),
            source,
        }
    })
}

fn resolves_to_regular_file(path: &Path, entry: &fs::Metadata) -> Result<bool, ConfigLoadError> {
    regular_entry(path, entry).map_err(|source| ConfigLoadError::OperatorProbe {
        path: path.to_owned(),
        source,
    })
}

fn parse_operator(path: &Path) -> Result<TomlTree, ConfigLoadError> {
    let bytes = fs::read(path).map_err(|source| ConfigLoadError::OperatorRead {
        path: path.to_owned(),
        source,
    })?;
    Ok(TomlTree::parse(path, &bytes)?)
}

fn parse_candidate(text: Option<&str>) -> Result<TomlTree, TomlParseError> {
    match text {
        Some(text) => TomlTree::parse(Path::new(CANDIDATE_ORIGIN), text.as_bytes()),
        None => Ok(empty_tree(CANDIDATE_ORIGIN)),
    }
}

fn empty_tree(origin: impl Into<PathBuf>) -> TomlTree {
    TomlTree {
        origin: origin.into(),
        root: TomlTable(IndexMap::new()),
    }
}

/// The managed configuration and the warnings the caller should log for this read.
#[derive(Debug)]
pub struct ManagedRootsInput {
    /// The parsed managed document, or an empty tree when the file is absent.
    pub tree: TomlTree,
    /// Warnings about ignored legacy input. Boot inspection observes backups separately.
    pub warnings: Vec<String>,
}

/// Failure to load the installed managed roots before decoding the combined configuration.
#[derive(Debug, thiserror::Error)]
pub enum ManagedRootsLoadError {
    /// The installed files need operator recovery before starting.
    #[error("{message}")]
    Refused {
        /// Recovery instructions for the files found in the selected directory.
        message: String,
        /// The redacted parser failure, when damaged TOML caused the refusal.
        #[source]
        source: Option<TomlParseError>,
    },
    /// A managed roots path cannot be read or inspected.
    #[error("{path} cannot be read: {source}", path = path_text(path))]
    Io {
        /// The path being inspected or read.
        path: PathBuf,
        /// The filesystem error.
        #[source]
        source: io::Error,
    },
    /// The parser could not run.
    #[error(transparent)]
    Parser(#[from] TomlParseError),
}

/// Disk load entry points call this with the selected absolute data directory to read installed roots.
pub fn load_managed_roots(data_dir: &Path) -> Result<ManagedRootsInput, ManagedRootsLoadError> {
    let live = data_dir.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    let legacy = data_dir.join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE);
    let backup = ManagedRootsFile::backup_path(&live).map_err(|source| roots_io(&live, source))?;
    let legacy_backup =
        ManagedRootsFile::backup_path(&legacy).map_err(|source| roots_io(&legacy, source))?;
    let live_kind = roots_entry(&live)?;
    let legacy_kind = roots_entry(&legacy)?;
    // Only regular backups can restore roots. A broken link cannot, and one that cannot be inspected refuses.
    let recovery = RootsRecovery {
        live: &live,
        backup: regular_backup(&backup)?,
        legacy: &legacy,
        has_legacy: legacy_kind != RootsEntry::Absent,
        legacy_backup: regular_backup(&legacy_backup)?,
    };

    match live_kind {
        RootsEntry::NonRegular => {
            return Err(recovery.refuse(None, Some(&live), None));
        }
        RootsEntry::Absent => {
            let move_aside = (legacy_kind == RootsEntry::NonRegular).then_some(legacy.as_path());
            if recovery.backup.is_some() {
                return Err(recovery.refuse(Some("it is MISSING"), move_aside, None));
            }
            if recovery.has_legacy || recovery.legacy_backup.is_some() {
                return Err(recovery.refuse(None, move_aside, None));
            }
            return Ok(ManagedRootsInput {
                tree: TomlTree {
                    origin: live,
                    root: TomlTable(IndexMap::new()),
                },
                warnings: Vec::new(),
            });
        }
        RootsEntry::Regular => {}
    }

    let bytes = fs::read(&live).map_err(|source| roots_io(&live, source))?;
    let tree = match TomlTree::parse(&live, &bytes) {
        Ok(tree) => tree,
        Err(error @ TomlParseError::Spawn { .. }) => return Err(error.into()),
        Err(error) => {
            let fault = format!("it does not parse: {error}");
            return Err(recovery.refuse(Some(&fault), None, Some(error)));
        }
    };
    // A present value of the wrong type still belongs to the shared decoder's type checks.
    if tree.root().get(ConfigInputCatalog::ROOTS_PATH).is_none() {
        return Err(recovery.refuse(
            Some("it carries no [roots] table (empty, or truncated)"),
            None,
            None,
        ));
    }
    let mut warnings = Vec::new();
    if recovery.has_legacy {
        warnings.push(format!(
            "Ignoring {} because {} is present.",
            path_text(&legacy),
            path_text(&live)
        ));
    }
    Ok(ManagedRootsInput { tree, warnings })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootsEntry {
    Absent,
    Regular,
    NonRegular,
}

fn attributes_or_absent(attributes: io::Result<fs::Metadata>) -> io::Result<Option<fs::Metadata>> {
    match attributes {
        Ok(attributes) => Ok(Some(attributes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn roots_entry(path: &Path) -> Result<RootsEntry, ManagedRootsLoadError> {
    Ok(
        match attributes_or_absent(fs::symlink_metadata(path))
            .map_err(|source| roots_io(path, source))?
        {
            None => RootsEntry::Absent,
            // Check the entry before following it so broken links cannot look like absent files.
            Some(attributes) => {
                if regular_entry(path, &attributes).map_err(|source| roots_io(path, source))? {
                    RootsEntry::Regular
                } else {
                    RootsEntry::NonRegular
                }
            }
        },
    )
}

/// Only a backup that resolves to a regular file counts. A missing backup, a directory or a broken link is
/// no backup; one that cannot be inspected refuses, because it could hide a backup recovery needs.
pub(crate) fn regular_backup(path: &Path) -> Result<Option<&Path>, ManagedRootsLoadError> {
    let regular = attributes_or_absent(fs::symlink_metadata(path))
        .and_then(|entry| entry.map_or(Ok(false), |entry| regular_entry(path, &entry)))
        .map_err(|source| roots_io(path, source))?;
    Ok(regular.then_some(path))
}

/// Whether an existing entry resolves to a regular file. A link counts by its target, and a broken link
/// (missing target, a loop, or a path through a regular file) does not. Any other failure to follow a
/// link is returned, so an entry that cannot be inspected is never taken for a non-regular one.
fn regular_entry(path: &Path, entry: &fs::Metadata) -> io::Result<bool> {
    if !entry.is_symlink() {
        return Ok(entry.is_file());
    }
    match fs::metadata(path) {
        Ok(target) => Ok(target.is_file()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        // `io::ErrorKind::FilesystemLoop` is unstable, so a loop is matched by its errno.
        Err(error) if error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn roots_io(path: &Path, source: io::Error) -> ManagedRootsLoadError {
    ManagedRootsLoadError::Io {
        path: path.to_owned(),
        source,
    }
}

struct RootsRecovery<'a> {
    live: &'a Path,
    backup: Option<&'a Path>,
    legacy: &'a Path,
    has_legacy: bool,
    legacy_backup: Option<&'a Path>,
}

impl RootsRecovery<'_> {
    fn refuse(
        &self,
        fault: Option<&str>,
        move_aside: Option<&Path>,
        source: Option<TomlParseError>,
    ) -> ManagedRootsLoadError {
        let live = path_text(self.live);
        let legacy = path_text(self.legacy);
        let start_over =
            format!("To start over with CONTENT_DIR only, write an empty [roots] table to {live}.");
        let mut message = move_aside.map_or_else(String::new, |path| {
            format!(
                "{} is not a regular file. Move it aside first. ",
                path_text(path)
            )
        });

        if let Some(fault) = fault {
            let _ = write!(
                message,
                "{live} is the machine-managed roots file and {fault}. "
            );
        }
        if fault.is_some() || move_aside == Some(self.live) {
            message.push_str(
                "Refusing to start rather than serve a topology that may have lost roots: booting \
                 without them would 404 every page they hold, which reads as deleted rather than \
                 as an outage. Remedies: ",
            );
            if let Some(backup) = self.backup {
                let _ = write!(
                    message,
                    "restore the last-known-good with `mv {} {live}`.",
                    path_text(backup)
                );
            } else {
                message.push_str("restore it from a backup.");
            }
            let _ = write!(message, " {start_over}");
            if self.has_legacy {
                let _ = write!(
                    message,
                    " To keep the roots defined in {legacy}, convert {legacy} to {live}."
                );
            }
            if let Some(backup) = self.legacy_backup {
                let backup = path_text(backup);
                if self.has_legacy {
                    let _ = write!(
                        message,
                        " If recovery is needed, restore {backup} to {legacy} before converting."
                    );
                } else {
                    let _ = write!(
                        message,
                        " To recover the legacy topology instead, restore {backup} to {legacy}, then convert {legacy} to {live}."
                    );
                }
            }
        } else {
            if self.has_legacy {
                let _ = write!(message, "Convert {legacy} to {live} before starting. ");
                if let Some(backup) = self.legacy_backup {
                    let _ = write!(
                        message,
                        "If recovery is needed, restore {} to {legacy} before converting. ",
                        path_text(backup)
                    );
                }
            } else if let Some(backup) = self.legacy_backup {
                let _ = write!(
                    message,
                    "Restore {} to {legacy}, then convert {legacy} to {live} before starting. ",
                    path_text(backup)
                );
            }
            message.push_str(&start_over);
        }
        ManagedRootsLoadError::Refused { message, source }
    }
}

// The syntax pre-pass bounds value nesting and records the position of the first overlong key.
// `Document::parse` rejects keys with more than 80 segments. This stack covers the bounded
// recursion needed to parse and drop complete or partial trees.
const PARSER_STACK_SIZE: usize = 32 * 1024 * 1024;

// The nesting limit `Document::parse` applies to arrays and inline tables.
const VALUE_NESTING_LIMIT: u32 = 80;

// The maximum number of segments `Document::parse` accepts in one key.
const KEY_SEGMENT_LIMIT: usize = 80;

/// A source location with a zero-based byte offset and one-based line and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TomlPosition {
    /// Offset into the original input bytes.
    pub byte_offset: usize,
    /// Line number delimited by LF, including in CRLF input.
    pub line: usize,
    /// Column measured in Unicode scalar values, excluding a leading BOM.
    pub column: usize,
}

impl fmt::Display for TomlPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// Failure to parse a TOML configuration document.
#[derive(Debug, thiserror::Error)]
pub enum TomlParseError {
    /// The document is not valid TOML.
    #[error("{path}:{position}: invalid TOML", path = path_text(path))]
    Syntax {
        /// The source of the malformed document.
        path: PathBuf,
        /// The parser's error location, with a document-start fallback for unlocated errors.
        position: TomlPosition,
    },
    /// The document is not valid UTF-8.
    #[error("{path}:{position}: invalid UTF-8 at byte {offset}", path = path_text(path), offset = position.byte_offset)]
    InvalidUtf8 {
        /// The source of the malformed document.
        path: PathBuf,
        /// The end of the valid UTF-8 prefix, including the original byte offset.
        position: TomlPosition,
    },
    /// The parser thread could not be started.
    #[error("{path}: could not start TOML parser thread", path = path_text(path))]
    Spawn {
        /// The source document that could not be parsed.
        path: PathBuf,
        /// The operating system error from starting the thread.
        #[source]
        source: io::Error,
    },
}

/// An ordered tree of literal configuration values and their source locations.
///
/// General tree walks must be iterative because valid input can produce a tree about 6,600 levels deep.
#[derive(Debug)]
pub struct TomlTree {
    origin: PathBuf,
    root: TomlTable,
}

impl TomlTree {
    /// Parses the bytes of a TOML configuration document from the given origin.
    ///
    /// TOML strings are literal configuration inputs, with no interpolation or file includes.
    pub fn parse(origin: &Path, bytes: &[u8]) -> Result<Self, TomlParseError> {
        let source = std::str::from_utf8(bytes).map_err(|error| {
            let offset = error.valid_up_to();
            let prefix = std::str::from_utf8(&bytes[..offset]).unwrap_or_default();
            TomlParseError::InvalidUtf8 {
                path: origin.to_owned(),
                position: SourcePositions::new(prefix).at(offset),
            }
        })?;
        thread::scope(|scope| {
            let parser = thread::Builder::new()
                .name("toml-config-parser".into())
                .stack_size(PARSER_STACK_SIZE)
                .spawn_scoped(scope, || {
                    let positions = SourcePositions::new(source);
                    let overlong_key =
                        precheck_syntax(source).map_err(|offset| TomlParseError::Syntax {
                            path: origin.to_owned(),
                            position: positions.at(offset),
                        })?;
                    let document = Document::parse(source).map_err(|error| {
                        // The parser's message and source excerpt can carry credentials.
                        let offset = error.span().map(|span| span.start).or(overlong_key);
                        TomlParseError::Syntax {
                            path: origin.to_owned(),
                            position: positions.at(offset.unwrap_or(0)),
                        }
                    })?;
                    Ok(Self {
                        origin: origin.to_owned(),
                        root: positions.table(document.into_table()),
                    })
                })
                .map_err(|source| TomlParseError::Spawn {
                    path: origin.to_owned(),
                    source,
                })?;
            parser
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }

    /// Returns the source of this configuration document.
    pub fn origin(&self) -> &Path {
        &self.origin
    }

    /// Returns the top-level configuration entries in document order.
    pub fn root(&self) -> &TomlTable {
        &self.root
    }
}

impl fmt::Display for TomlTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TOML configuration from {}", path_text(&self.origin))
    }
}

impl Drop for TomlTree {
    fn drop(&mut self) {
        // Dotted keys inside nested inline tables can make the tree much deeper than the parser's nesting limit.
        let mut pending: Vec<_> = std::mem::take(&mut self.root.0).into_values().collect();
        while let Some(node) = pending.pop() {
            match node.value {
                TomlValue::Table(table) => pending.extend(table.0.into_values()),
                TomlValue::Array(nodes) => pending.extend(nodes),
                _ => {}
            }
        }
    }
}

/// Checks event syntax and records the first overlong key's location because the tree parser omits it.
///
/// After a syntax error the parser recovers and keeps going, but its count of open arrays and
/// inline tables can then drift below zero, so a later line could nest without bound. Refusing
/// every open after the first error, or past the nesting limit, bounds this pass. The receivers
/// match `Document::parse`'s own, so the first error is the one it would report.
fn precheck_syntax(source: &str) -> Result<Option<usize>, usize> {
    let first = Cell::new(None);
    let source = Source::new(source);
    let tokens = source.lex().into_vec();
    let mut opens = OpenUntilError {
        first_error: &first,
        key_segments: 0,
        overlong_key: None,
    };
    let mut whitespace = ValidateWhitespace::new(&mut opens, source);
    let mut receiver = RecursionGuard::new(&mut whitespace, VALUE_NESTING_LIMIT);
    parse_document(&tokens, &mut receiver, &mut FirstError(&first));
    first.get().map_or(Ok(opens.overlong_key), Err)
}

/// Keeps only the offset of the first reported error.
struct FirstError<'a>(&'a Cell<Option<usize>>);

impl ErrorSink for FirstError<'_> {
    fn report_error(&mut self, error: ParseError) {
        if self.0.get().is_none() {
            self.0
                .set(Some(error.unexpected().map_or(0, |span| span.start())));
        }
    }
}

/// Bounds error recovery and tracks dotted key locations.
struct OpenUntilError<'a> {
    first_error: &'a Cell<Option<usize>>,
    key_segments: usize,
    overlong_key: Option<usize>,
}

impl EventReceiver for OpenUntilError<'_> {
    fn inline_table_open(&mut self, _: Span, _: &mut dyn ErrorSink) -> bool {
        self.first_error.get().is_none()
    }

    fn array_open(&mut self, _: Span, _: &mut dyn ErrorSink) -> bool {
        self.first_error.get().is_none()
    }

    fn simple_key(&mut self, span: Span, _: Option<Encoding>, _: &mut dyn ErrorSink) {
        self.key_segments += 1;
        if self.key_segments > KEY_SEGMENT_LIMIT && self.overlong_key.is_none() {
            self.overlong_key = Some(span.start());
        }
    }

    fn key_val_sep(&mut self, _: Span, _: &mut dyn ErrorSink) {
        self.key_segments = 0;
    }

    fn std_table_close(&mut self, _: Span, _: &mut dyn ErrorSink) {
        self.key_segments = 0;
    }

    fn array_table_close(&mut self, _: Span, _: &mut dyn ErrorSink) {
        self.key_segments = 0;
    }
}

/// Configuration entries in order of first appearance in the document.
pub struct TomlTable(IndexMap<String, TomlNode>);

impl TomlTable {
    /// Finds a literal key in this table, including a quoted key containing dots.
    pub fn get(&self, key: &str) -> Option<&TomlNode> {
        self.0.get(key)
    }

    /// Iterates over keys and their values in document order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &TomlNode)> {
        self.0.iter().map(|(key, node)| (key.as_str(), node))
    }

    fn ordered(mut entries: IndexMap<String, TomlNode>) -> Self {
        // An implicit table can be declared explicitly later. Keep its rank from its first appearance.
        entries.sort_by(|_, a, _, b| a.position.byte_offset.cmp(&b.position.byte_offset));
        Self(entries)
    }
}

impl fmt::Debug for TomlTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TomlTable").finish_non_exhaustive()
    }
}

/// A literal value with its position in the document returned by `TomlTree::origin`.
#[derive(Debug)]
pub struct TomlNode {
    position: TomlPosition,
    value: TomlValue,
}

impl TomlNode {
    /// Returns the value's location, or the table's first appearance for a table entry.
    pub fn position(&self) -> TomlPosition {
        self.position
    }

    /// Returns the literal value for decoding.
    pub fn value(&self) -> &TomlValue {
        &self.value
    }
}

/// TOML value kinds before configuration-specific type checks.
pub enum TomlValue {
    /// A string decoded according to TOML quoting and escapes.
    String(String),
    /// A signed 64-bit TOML integer.
    Integer {
        /// The parsed integer.
        value: i64,
    },
    /// A TOML floating-point number, including infinities and NaN.
    Float {
        /// The parsed floating-point number.
        value: f64,
    },
    /// A TOML boolean.
    Boolean(bool),
    /// A TOML date, time, or date-time.
    Datetime(toml_edit::Datetime),
    /// An array of values or of table declarations, in document order.
    Array(Vec<TomlNode>),
    /// A table, including inline tables and tables formed by dotted keys.
    Table(TomlTable),
}

impl fmt::Debug for TomlValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Any value may be sensitive until the decoder knows which input it belongs to.
        f.debug_struct("TomlValue").finish_non_exhaustive()
    }
}

struct SourcePositions<'a> {
    source: &'a str,
    line_starts: Vec<usize>,
    continuation_bytes: Vec<usize>,
}

enum BuildNode {
    Visit(Item),
    Table { offset: usize, keys: Vec<String> },
    Array { offset: usize, len: usize },
}

impl BuildNode {
    fn queue_entries(
        pending: &mut Vec<Self>,
        entries: impl Iterator<Item = (String, Item)>,
    ) -> Vec<String> {
        entries
            .filter(|(_, item)| !item.is_none())
            .map(|(key, item)| {
                pending.push(Self::Visit(item));
                key
            })
            .collect()
    }

    fn queue_table(
        pending: &mut Vec<Self>,
        offset: usize,
        entries: impl Iterator<Item = (String, Item)>,
    ) {
        let start = pending.len();
        let keys = Self::queue_entries(pending, entries);
        pending.insert(start, Self::Table { offset, keys });
    }

    fn queue_array(pending: &mut Vec<Self>, offset: usize, items: impl Iterator<Item = Item>) {
        let start = pending.len();
        pending.extend(items.map(Self::Visit));
        let len = pending.len() - start;
        pending.insert(start, Self::Array { offset, len });
    }
}

impl<'a> SourcePositions<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            line_starts: std::iter::once(0)
                .chain(source.match_indices('\n').map(|(offset, _)| offset + 1))
                .collect(),
            continuation_bytes: source
                .bytes()
                .enumerate()
                .filter_map(|(offset, byte)| (byte & 0xc0 == 0x80).then_some(offset))
                .collect(),
        }
    }

    fn at(&self, byte_offset: usize) -> TomlPosition {
        let line = self
            .line_starts
            .partition_point(|&start| start <= byte_offset);
        let column_start = self.line_starts[line - 1];
        let char_boundary = self.source.floor_char_boundary(byte_offset);
        // Only the first byte of each Unicode scalar contributes to the column.
        let continuations_before_line = self
            .continuation_bytes
            .partition_point(|&offset| offset < column_start);
        let continuations_before_column = self
            .continuation_bytes
            .partition_point(|&offset| offset < char_boundary);
        let continuations_on_line = continuations_before_column - continuations_before_line;
        let bom_column =
            usize::from(line == 1 && char_boundary > 0 && self.source.starts_with('\u{feff}'));
        TomlPosition {
            byte_offset,
            line,
            column: char_boundary - column_start - continuations_on_line - bom_column + 1,
        }
    }

    fn table(&self, table: Table) -> TomlTable {
        // Consume the parser tree on a work stack so deeply nested tables need no recursive walk or drop.
        let mut pending = Vec::new();
        let root_keys = BuildNode::queue_entries(&mut pending, table.into_iter());
        let mut nodes = Vec::new();
        while let Some(task) = pending.pop() {
            let (offset, value) = match task {
                BuildNode::Table { offset, keys } => {
                    let children = nodes.drain(nodes.len() - keys.len()..).rev();
                    let table = TomlTable::ordered(keys.into_iter().zip(children).collect());
                    (offset, TomlValue::Table(table))
                }
                BuildNode::Array { offset, len } => {
                    // The work stack visits siblings in reverse input order.
                    let children = nodes.drain(nodes.len() - len..).rev().collect();
                    (offset, TomlValue::Array(children))
                }
                BuildNode::Visit(item) => {
                    let offset = item.span().map_or(0, |span| span.start);
                    let value = match item {
                        Item::None => continue,
                        Item::Table(table) => {
                            BuildNode::queue_table(&mut pending, offset, table.into_iter());
                            continue;
                        }
                        Item::ArrayOfTables(tables) => {
                            BuildNode::queue_array(
                                &mut pending,
                                offset,
                                tables.into_iter().map(Item::Table),
                            );
                            continue;
                        }
                        Item::Value(Value::Array(values)) => {
                            BuildNode::queue_array(
                                &mut pending,
                                offset,
                                values.into_iter().map(Item::Value),
                            );
                            continue;
                        }
                        Item::Value(Value::InlineTable(table)) => {
                            BuildNode::queue_table(
                                &mut pending,
                                offset,
                                table
                                    .into_iter()
                                    .map(|(key, value)| (key, Item::Value(value))),
                            );
                            continue;
                        }
                        Item::Value(Value::String(value)) => TomlValue::String(value.into_value()),
                        Item::Value(Value::Integer(value)) => TomlValue::Integer {
                            value: value.into_value(),
                        },
                        Item::Value(Value::Float(value)) => TomlValue::Float {
                            value: value.into_value(),
                        },
                        Item::Value(Value::Boolean(value)) => {
                            TomlValue::Boolean(value.into_value())
                        }
                        Item::Value(Value::Datetime(value)) => {
                            TomlValue::Datetime(value.into_value())
                        }
                    };
                    (offset, value)
                }
            };
            nodes.push(self.node(offset, value));
        }
        TomlTable::ordered(root_keys.into_iter().zip(nodes.into_iter().rev()).collect())
    }

    fn node(&self, mut offset: usize, value: TomlValue) -> TomlNode {
        if let TomlValue::Table(table) = &value
            && let Some((_, first)) = table.iter().next()
        {
            offset = offset.min(first.position.byte_offset);
        }
        TomlNode {
            position: self.at(offset),
            value,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    const SECRET: &str = "config-secret-sentinel";

    mod entry_points {
        use std::os::unix::fs::PermissionsExt as _;
        use std::os::unix::fs::symlink;
        use std::sync::{Arc, Mutex};

        use tempfile::TempDir;

        use super::*;
        use crate::{AuthMode, ConfigBootInspector, ConfigSource, RootsOrigin, invocation_path};

        // This spelling is valid in both configuration formats, so restoring a legacy file can
        // use the same settings before they are copied to the TOML path.
        const HOST_TOML: &str = "host = \"127.0.0.2\"\nauth.mode = \"builtin\"\n";

        struct Files {
            _temp: TempDir,
            base: PathBuf,
            data: PathBuf,
            env: IndexMap<String, String>,
        }

        impl Files {
            fn new() -> Self {
                let temp = tempfile::tempdir().unwrap();
                let base = temp.path().to_owned();
                let data = base.join("data");
                let content = base.join("content");
                fs::create_dir(&data).unwrap();
                let env = IndexMap::from([
                    ("DATA_DIR".to_owned(), text(&data)),
                    ("CONTENT_DIR".to_owned(), text(&content)),
                ]);
                Self {
                    _temp: temp,
                    base,
                    data,
                    env,
                }
            }

            fn operator(&self) -> PathBuf {
                self.data.join(OPERATOR_FILE)
            }

            fn managed(&self) -> PathBuf {
                self.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE)
            }

            fn disk(&self) -> Result<PlainbaseConfig, ConfigLoadError> {
                ConfigLoader::from_env_and_file(&self.env, &self.base, &self.base)
            }

            fn candidate(&self, text: Option<&str>) -> Result<PlainbaseConfig, ConfigLoadError> {
                ConfigLoader::from_env_and_candidate_roots(text, &self.env, &self.base, &self.base)
            }
        }

        fn text(path: &Path) -> String {
            path.to_str().unwrap().to_owned()
        }

        #[test]
        fn operator_and_managed_entries_retain_regular_file_follow_behavior_across_nio_entry_kinds()
        {
            for kind in ["dangling symlink", "regular symlink", "directory"] {
                let files = Files::new();
                let operator = files.operator();
                match kind {
                    "directory" => fs::create_dir(&operator).unwrap(),
                    "regular symlink" => {
                        fs::write(
                            files.data.join("operator-target.toml"),
                            "host = \"127.0.0.2\"",
                        )
                        .unwrap();
                        symlink("operator-target.toml", &operator).unwrap();
                        assert!(operator.is_file());
                        assert!(operator.symlink_metadata().unwrap().is_symlink());
                    }
                    _ => {
                        symlink("operator-missing.toml", &operator).unwrap();
                        assert!(!operator.is_file());
                    }
                }
                if kind == "regular symlink" {
                    assert_eq!(files.disk().unwrap().host, "127.0.0.2");
                    assert_eq!(files.candidate(None).unwrap().host, "127.0.0.2");
                } else {
                    assert_operator_refused(&files, &operator);
                    let displaced = files.data.join("displaced");
                    fs::rename(&operator, &displaced).unwrap();
                    fs::write(&operator, HOST_TOML).unwrap();
                    assert_operator_restored(&files, &operator);
                }
            }
        }

        #[test]
        fn malformed_operator_precedes_missing_roots_with_toml_backup() {
            let files = Files::new();
            let operator = files.operator();
            let backup = ManagedRootsFile::backup_path(&files.managed()).unwrap();
            fs::write(&operator, format!("host = \"{SECRET}\"\nport = [\n")).unwrap();
            fs::write(&backup, "[roots]\n").unwrap();
            let error = files.disk().unwrap_err();
            assert!(
                matches!(&error, ConfigLoadError::Toml(TomlParseError::Syntax { path, .. }) if path == &operator),
                "{error}"
            );
            assert!(!error.to_string().contains(SECRET));
        }

        fn assert_operator_refused(files: &Files, path: &Path) {
            for result in [
                files.disk(),
                files.candidate(None),
                files.candidate(Some("[roots]")),
            ] {
                let error = result.unwrap_err();
                assert!(
                    matches!(&error, ConfigLoadError::NonRegularOperator { path: found } if found == path)
                );
                assert_eq!(
                    error.to_string(),
                    format!(
                        "{} is not a regular file. Restore it or repair the link before starting.",
                        path_text(path)
                    )
                );
            }
        }

        fn assert_operator_restored(files: &Files, path: &Path) {
            if path.ends_with(LEGACY_OPERATOR_FILE) {
                for result in [files.disk(), files.candidate(None)] {
                    assert!(matches!(
                        result,
                        Err(ConfigLoadError::UnconvertedOperator { legacy, toml })
                            if legacy == path && toml == files.operator()
                    ));
                }
                fs::copy(path, files.operator()).unwrap();
            }
            let content = files.base.join("content");
            fs::create_dir_all(&content).unwrap();
            for result in [files.disk(), files.candidate(None)] {
                let config = result.unwrap();
                assert_eq!(config.host, "127.0.0.2");
                assert_eq!(config.auth.mode, AuthMode::Builtin);
                assert_eq!(
                    ConfigBootInspector::require_content_dir(&config).unwrap(),
                    content
                );
                assert!(
                    ConfigBootInspector::boot_refusals(&config)
                        .unwrap()
                        .is_empty()
                );
            }
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum BadOperator {
            Directory,
            DirectoryLink,
            DanglingLink,
            DanglingLinkWithoutParent,
            DeviceLink,
            LinkThroughRegularFile,
            LinkToItself,
        }

        impl BadOperator {
            fn install(self, entry: &Path, base: &Path) -> Option<PathBuf> {
                let target = match self {
                    Self::Directory => {
                        fs::create_dir(entry).unwrap();
                        return None;
                    }
                    Self::DirectoryLink => {
                        let directory = base.join("target");
                        fs::create_dir(&directory).unwrap();
                        directory
                    }
                    Self::DanglingLink => base.join("target"),
                    Self::DanglingLinkWithoutParent => base.join("missing/target"),
                    Self::DeviceLink => PathBuf::from("/dev/null"),
                    Self::LinkThroughRegularFile => {
                        let file = base.join("regular-file");
                        fs::write(&file, "").unwrap();
                        file.join("target")
                    }
                    Self::LinkToItself => entry.to_owned(),
                };
                symlink(&target, entry).unwrap();
                Some(target)
            }
        }

        #[test]
        fn non_regular_operator_files_refuse_until_restored_or_the_link_is_repaired() {
            for name in [OPERATOR_FILE, LEGACY_OPERATOR_FILE] {
                for kind in [
                    BadOperator::Directory,
                    BadOperator::DirectoryLink,
                    BadOperator::DanglingLink,
                    BadOperator::DanglingLinkWithoutParent,
                    BadOperator::DeviceLink,
                    BadOperator::LinkThroughRegularFile,
                    BadOperator::LinkToItself,
                ] {
                    let files = Files::new();
                    let entry = files.data.join(name);
                    let target = kind.install(&entry, &files.base);
                    assert_operator_refused(&files, &entry);
                    if name == LEGACY_OPERATOR_FILE {
                        fs::write(files.operator(), HOST_TOML).unwrap();
                        let (result, warnings) = warnings_from(|| files.disk());
                        assert_eq!(result.unwrap().auth.mode, AuthMode::Builtin);
                        assert_eq!(warnings, [ignored(&entry, &files.operator())]);
                        fs::remove_file(files.operator()).unwrap();
                    } else {
                        fs::write(files.data.join(LEGACY_OPERATOR_FILE), HOST_TOML).unwrap();
                        assert_operator_refused(&files, &entry);
                    }
                    let displaced = files.data.join("displaced-operator");
                    fs::rename(&entry, &displaced).unwrap();
                    fs::write(&entry, HOST_TOML).unwrap();
                    assert_operator_restored(&files, &entry);

                    if let Some(target) = target {
                        if entry != files.operator() {
                            fs::remove_file(files.operator()).unwrap();
                        }
                        fs::remove_file(&entry).unwrap();
                        fs::rename(displaced, &entry).unwrap();
                        assert_operator_refused(&files, &entry);
                        match kind {
                            BadOperator::DirectoryLink => {
                                fs::rename(&target, files.base.join("displaced-target")).unwrap();
                                fs::write(target, HOST_TOML).unwrap();
                            }
                            BadOperator::LinkThroughRegularFile => {
                                let directory = target.parent().unwrap();
                                fs::remove_file(directory).unwrap();
                                fs::create_dir(directory).unwrap();
                                fs::write(target, HOST_TOML).unwrap();
                            }
                            BadOperator::DeviceLink | BadOperator::LinkToItself => {
                                let repaired = files.base.join("repaired-target");
                                fs::write(&repaired, HOST_TOML).unwrap();
                                fs::remove_file(&entry).unwrap();
                                symlink(repaired, &entry).unwrap();
                            }
                            _ => {
                                fs::create_dir_all(target.parent().unwrap()).unwrap();
                                fs::write(target, HOST_TOML).unwrap();
                            }
                        }
                        assert_operator_restored(&files, &entry);
                        assert!(entry.symlink_metadata().unwrap().is_symlink());
                    }
                }
            }
        }

        #[derive(Clone, Default)]
        struct Warnings(Arc<Mutex<Vec<String>>>);

        impl tracing::Subscriber for Warnings {
            fn register_callsite(
                &self,
                _: &'static tracing::Metadata<'static>,
            ) -> tracing::subscriber::Interest {
                tracing::subscriber::Interest::sometimes()
            }
            fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
                *metadata.level() == tracing::Level::WARN
            }
            fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
            fn event(&self, event: &tracing::Event<'_>) {
                struct Message(String);
                impl tracing::field::Visit for Message {
                    fn record_debug(
                        &mut self,
                        field: &tracing::field::Field,
                        value: &dyn fmt::Debug,
                    ) {
                        if field.name() == "message" {
                            self.0 = format!("{value:?}");
                        }
                    }
                }
                let mut message = Message(String::new());
                event.record(&mut message);
                self.0.lock().unwrap().push(message.0);
            }
            fn enter(&self, _: &tracing::span::Id) {}
            fn exit(&self, _: &tracing::span::Id) {}
        }

        fn warnings_from<T>(action: impl FnOnce() -> T) -> (T, Vec<String>) {
            let warnings = Warnings::default();
            let dispatch = tracing::Dispatch::new(warnings.clone());
            let result = tracing::dispatcher::with_default(&dispatch, action);
            let messages = std::mem::take(&mut *warnings.0.lock().unwrap());
            (result, messages)
        }

        fn ignored(path: &Path, current: &Path) -> String {
            format!(
                "Ignoring {} because {} is present.",
                path_text(path),
                path_text(current)
            )
        }

        #[test]
        fn operator_only_legacy_refuses_then_conversion_preserves_the_old_file_and_warns() {
            let files = Files::new();
            let legacy = files.data.join(LEGACY_OPERATOR_FILE);
            let operator = files.operator();
            let legacy_text = "host = \"127.0.0.3\"\nauth { mode = builtin }";
            fs::write(&legacy, legacy_text).unwrap();
            for result in [
                files.disk(),
                files.candidate(None),
                files.candidate(Some("[roots]")),
            ] {
                let error = result.unwrap_err();
                assert!(
                    matches!(&error, ConfigLoadError::UnconvertedOperator { legacy: found, toml } if found == &legacy && toml == &operator)
                );
                assert_eq!(
                    error.to_string(),
                    format!(
                        "Convert {} to {} before starting.",
                        path_text(&legacy),
                        path_text(&operator)
                    )
                );
            }
            assert!(!operator.exists());
            fs::create_dir(files.base.join("content")).unwrap();
            fs::write(
                &operator,
                "host = \"127.0.0.3\"\n[auth]\nmode = \"builtin\"\n",
            )
            .unwrap();
            for result in [files.disk(), files.candidate(None)] {
                let config = result.unwrap();
                assert_eq!(config.host, "127.0.0.3");
                assert_eq!(config.auth.mode, AuthMode::Builtin);
                assert!(
                    ConfigBootInspector::boot_refusals(&config)
                        .unwrap()
                        .is_empty()
                );
            }
            fs::write(&operator, HOST_TOML).unwrap();
            for (result, warnings) in [
                warnings_from(|| files.disk()),
                warnings_from(|| files.candidate(None)),
            ] {
                let config = result.unwrap();
                assert_eq!(config.host, "127.0.0.2");
                assert_eq!(config.auth.mode, AuthMode::Builtin);
                assert_eq!(warnings, [ignored(&legacy, &operator)]);
            }
            assert_eq!(fs::read_to_string(legacy).unwrap(), legacy_text);
        }

        #[test]
        fn local_enabled_does_not_change_configuration_records_or_warnings() {
            let files = Files::new();
            let operator = files.operator();
            let legacy = files.data.join(LEGACY_OPERATOR_FILE);
            let legacy_managed = files.data.join(PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE);
            fs::write(&legacy, "unconverted operator input").unwrap();
            fs::write(&legacy_managed, "unconverted managed input").unwrap();
            fs::write(files.managed(), "[roots]\n").unwrap();
            let observe = || {
                warnings_from(|| {
                    ConfigLoader::observe_from_env_and_file(&files.env, &files.base, &files.base)
                        .unwrap()
                })
            };
            fs::write(&operator, HOST_TOML).unwrap();
            let (before, warnings_before) = observe();
            fs::write(&operator, format!("{HOST_TOML}\n[local]\nenabled = true\n")).unwrap();
            let (after, warnings_after) = observe();
            assert_eq!(before.config, after.config);
            assert_eq!(before.provenance.records(), after.provenance.records());
            assert_eq!(before.provenance.roots(), after.provenance.roots());
            assert_eq!(
                before.provenance.verification(),
                InputVerification::ResolvedUnverifiedExternalDependencies
            );
            assert_eq!(
                before.provenance.verification(),
                after.provenance.verification()
            );
            assert_eq!(
                warnings_before,
                [
                    ignored(&legacy, &operator),
                    ignored(&legacy_managed, &files.managed())
                ]
            );
            assert_eq!(warnings_before, warnings_after);
        }

        fn root_names(config: &PlainbaseConfig) -> Vec<&str> {
            config
                .roots
                .list()
                .iter()
                .map(|root| root.name.value())
                .collect()
        }

        #[test]
        fn candidate_isolated_from_all_installed_managed_inputs() {
            let candidate = "[roots.archive]\npath = \"../archive\"\n";
            for (name, installed) in [
                ("roots.conf", "legacy roots"),
                ("roots.conf.bak", "legacy backup"),
                ("roots.toml.bak", "[roots]\n"),
                ("roots.toml", "[roots.\n"),
                (
                    "roots.toml",
                    "[roots.notes]\npath = \"../installed-notes\"\n",
                ),
            ] {
                let files = Files::new();
                let installed_path = files.data.join(name);
                fs::write(&installed_path, installed).unwrap();
                fs::write(files.operator(), "[roots.docs]\npath = \"../docs\"\n[roots.notes]\npath = \"../operator-notes\"\n").unwrap();
                let disk_error = files.disk().unwrap_err();
                assert!(matches!(
                    disk_error,
                    ConfigLoadError::Managed(ManagedRootsLoadError::Refused { .. })
                        | ConfigLoadError::Decode(_)
                ));
                for (input, names) in [
                    (None, &["docs", "notes"][..]),
                    (Some(candidate), &["docs", "notes", "archive"][..]),
                    (Some("unrelated = true"), &["docs", "notes"][..]),
                ] {
                    let (observation, warnings) = warnings_from(|| {
                        ConfigLoader::observe_from_env_and_candidate_roots(
                            input,
                            &files.env,
                            &files.base,
                            &files.base,
                        )
                        .unwrap()
                    });
                    assert!(warnings.is_empty());
                    assert_eq!(root_names(&observation.config), names);
                    if input == Some(candidate) {
                        let archive = observation.config.roots.extras().last().unwrap();
                        let path = invocation_path(Path::new("../archive"), &files.base);
                        assert_eq!(archive.local_path(), Some(path.as_path()));
                        assert_eq!(
                            observation.provenance.roots().last().unwrap().source,
                            InputSource::CandidateRoots
                        );
                    }
                }
                assert_eq!(fs::read_to_string(installed_path).unwrap(), installed);
            }
        }

        #[test]
        fn present_wrong_type_roots_uses_the_shared_decoder_on_both_loads() {
            let files = Files::new();
            let wrong = "roots = false";
            let managed = files.managed();
            fs::write(&managed, wrong).unwrap();
            for (origin, result) in [
                (managed.as_path(), files.disk()),
                (Path::new(CANDIDATE_ORIGIN), files.candidate(Some(wrong))),
            ] {
                let error = result.unwrap_err();
                assert!(
                    matches!(&error, ConfigLoadError::Decode(DecoderInputError::WrongType { origin: found, line: 1, path, expected: "OBJECT", found: ty }) if found == origin && path == "roots" && ty == "BOOLEAN")
                );
                assert_eq!(
                    error.to_string(),
                    format!(
                        "{}: 1: roots has type BOOLEAN rather than OBJECT",
                        path_text(origin)
                    )
                );
            }
        }

        #[test]
        fn malformed_candidate_precedes_path_selection_and_malformed_operator() {
            let mut files = Files::new();
            fs::write(files.operator(), "broken = [").unwrap();
            for bad_path in [false, true] {
                if bad_path {
                    files.env.insert("DATA_DIR".to_owned(), String::new());
                }
                let error = files.candidate(Some("roots = [")).unwrap_err();
                assert!(
                    matches!(&error, ConfigLoadError::Toml(TomlParseError::Syntax { path, .. }) if path == Path::new(CANDIDATE_ORIGIN))
                );
            }
        }

        #[test]
        fn env_only_loading_ignores_malformed_config_files_and_backup_evidence() {
            let files = Files::new();
            let operator = files.operator();
            let managed = files.managed();
            let backup = ManagedRootsFile::backup_path(&managed).unwrap();
            let contents = [
                (&operator, "auth.mode ="),
                (&managed, "[roots."),
                (&backup, "[roots."),
            ];
            for (path, bytes) in contents {
                fs::write(path, bytes).unwrap();
            }
            let loaded = ConfigLoader::observe_from_env(&files.env, &files.base).unwrap();
            assert_eq!(
                loaded.provenance.verification(),
                InputVerification::EnvironmentOnly
            );
            let config = loaded.config;
            assert_eq!(config.content_dir, files.base.join("content"));
            assert_eq!(config.data_dir, files.data);
            assert_eq!(config.content_dir_source, ConfigSource::Env);
            assert_eq!(config.host, PlainbaseConfig::DEFAULT_HOST);
            assert_eq!(config.port, PlainbaseConfig::DEFAULT_PORT);
            assert_eq!(
                config.max_write_body_bytes,
                PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES
            );
            assert_eq!(
                config.max_asset_bytes,
                PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES
            );
            assert_eq!(config.roots.origin, RootsOrigin::Synthesized);
            assert_eq!(root_names(&config), ["docs"]);
            assert!(
                matches!(files.disk(), Err(ConfigLoadError::Toml(TomlParseError::Syntax { path, .. })) if path == operator)
            );
            for (path, bytes) in contents {
                assert_eq!(fs::read(path).unwrap(), bytes.as_bytes());
            }
        }

        #[test]
        fn file_side_data_directory_cannot_redirect_layered_loading() {
            let files = Files::new();
            let data_b = files.base.join("data-b");
            fs::create_dir(&data_b).unwrap();
            fs::write(
                files.operator(),
                format!("dataDir = {:?}\nhost = \"127.0.0.2\"", text(&data_b)),
            )
            .unwrap();
            fs::write(data_b.join(OPERATOR_FILE), "host = \"127.0.0.3\"").unwrap();
            for result in [files.disk(), files.candidate(None)] {
                let loaded = result.unwrap();
                assert_eq!(loaded.data_dir, files.data);
                assert_eq!(loaded.host, "127.0.0.2");
            }
        }

        #[test]
        fn shadowed_invalid_fields_preserve_eager_content_and_lazy_host_reads() {
            let mut files = Files::new();
            files
                .env
                .insert("PLAINBASE_HOST".to_owned(), "127.0.0.2".to_owned());
            fs::write(files.operator(), "host = []").unwrap();
            assert_eq!(files.disk().unwrap().host, "127.0.0.2");
            fs::write(files.operator(), "contentDir = []").unwrap();
            assert!(
                matches!(files.disk(), Err(ConfigLoadError::Decode(DecoderInputError::WrongType { path, .. })) if path == "contentDir")
            );
        }

        #[test]
        fn nonpositive_file_sizes_fall_back_while_nonpositive_environment_sizes_refuse() {
            let mut files = Files::new();
            fs::write(
                files.operator(),
                "maxWriteBodyBytes = 0\nmaxAssetBytes = -1",
            )
            .unwrap();
            let config = files.disk().unwrap();
            assert_eq!(
                config.max_write_body_bytes,
                PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES
            );
            assert_eq!(
                config.max_asset_bytes,
                PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES
            );
            files.env.insert(
                "PLAINBASE_MAX_WRITE_BODY_BYTES".to_owned(),
                "2097152".to_owned(),
            );
            files
                .env
                .insert("PLAINBASE_MAX_ASSET_BYTES".to_owned(), "3145728".to_owned());
            let config = files.disk().unwrap();
            assert_eq!(config.max_write_body_bytes, 2_097_152);
            assert_eq!(config.max_asset_bytes, 3_145_728);

            for name in [
                "PLAINBASE_MAX_WRITE_BODY_BYTES",
                "PLAINBASE_MAX_ASSET_BYTES",
            ] {
                let original = files.env.get(name).unwrap().clone();
                for value in ["0", "-1"] {
                    files.env.insert(name.to_owned(), value.to_owned());
                    assert!(
                        matches!(files.disk(), Err(ConfigLoadError::Decode(DecoderInputError::NonpositiveSize { name: found, .. })) if found == name)
                    );
                }
                files.env.insert(name.to_owned(), original);
            }
        }

        #[test]
        fn operator_toml_values_are_literal_and_env_still_overrides() {
            let mut files = Files::new();
            files.env.insert(
                "PATH".to_owned(),
                "deliberately-not-the-process-path".to_owned(),
            );
            fs::write(files.operator(), "host = \"${PATH}\"").unwrap();
            assert_eq!(files.disk().unwrap().host, "${PATH}");
            files
                .env
                .insert("PLAINBASE_HOST".to_owned(), "127.0.0.2".to_owned());
            assert_eq!(files.disk().unwrap().host, "127.0.0.2");
            fs::write(files.operator(), "host = ${PATH}").unwrap();
            assert!(matches!(
                files.disk(),
                Err(ConfigLoadError::Toml(TomlParseError::Syntax { .. }))
            ));
            fs::write(files.operator(), "include \"included.conf\"").unwrap();
            assert!(matches!(
                files.disk(),
                Err(ConfigLoadError::Toml(TomlParseError::Syntax { .. }))
            ));
        }

        #[test]
        fn a_retained_config_snapshot_does_not_observe_a_later_managed_roots_replacement() {
            let files = Files::new();
            let managed = files.managed();
            fs::write(
                &managed,
                format!(
                    "[roots.notes]\npath = {:?}",
                    text(&files.base.join("notes"))
                ),
            )
            .unwrap();
            let retained = files.disk().unwrap();
            fs::write(
                &managed,
                format!(
                    "[roots.archive]\npath = {:?}",
                    text(&files.base.join("archive"))
                ),
            )
            .unwrap();

            assert_eq!(root_names(&retained), ["docs", "notes"]);
            assert_eq!(retained.roots.origin, RootsOrigin::Explicit);
            assert!(!retained.roots.primary_declared);
            assert_eq!(
                retained
                    .roots
                    .managed
                    .iter()
                    .map(|root| root.value())
                    .collect::<Vec<_>>(),
                ["notes"]
            );
            let fresh = files.disk().unwrap();
            assert_eq!(root_names(&fresh), ["docs", "archive"]);
            assert_eq!(
                fresh
                    .roots
                    .managed
                    .iter()
                    .map(|root| root.value())
                    .collect::<Vec<_>>(),
                ["archive"]
            );
        }

        #[test]
        fn paired_invalid_from_env_values_preserve_storage_then_data_directory_before_port_and_auth()
         {
            let mut files = Files::new();
            files.env.extend([
                ("DATA_DIR".to_owned(), "bad\0data".to_owned()),
                ("PLAINBASE_STORAGE_BACKEND".to_owned(), "object".to_owned()),
                ("PLAINBASE_S3_BUCKET".to_owned(), "docs".to_owned()),
                (
                    "PLAINBASE_S3_ACCESS_KEY_ID".to_owned(),
                    "dummy-key".to_owned(),
                ),
                (
                    "PLAINBASE_S3_SECRET_ACCESS_KEY".to_owned(),
                    "dummy-secret".to_owned(),
                ),
                ("PLAINBASE_PORT".to_owned(), "not-a-port".to_owned()),
                ("PLAINBASE_AUTH_MODE".to_owned(), "not-a-mode".to_owned()),
            ]);
            let storage = ConfigLoader::from_env(&files.env, &files.base).unwrap_err();
            assert!(matches!(storage, DecoderInputError::MissingObjectEndpoint));
            assert_eq!(
                storage.to_string(),
                "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)"
            );
            files.env.insert(
                "PLAINBASE_S3_ENDPOINT".to_owned(),
                "https://acct.example.com".to_owned(),
            );
            let data = ConfigLoader::from_env(&files.env, &files.base).unwrap_err();
            assert!(
                matches!(&data, DecoderInputError::Path(StatePathsError::InvalidPath { input }) if input == "bad\0data")
            );
            assert_eq!(data.to_string(), "Nul character not allowed: bad\0data");
        }

        #[test]
        fn object_mode_file_poll_seconds_zero_and_negative_values_use_the_exact_default() {
            let mut files = Files::new();
            files.env.extend([
                (
                    "PLAINBASE_S3_ACCESS_KEY_ID".to_owned(),
                    "dummy-key".to_owned(),
                ),
                (
                    "PLAINBASE_S3_SECRET_ACCESS_KEY".to_owned(),
                    "dummy-secret".to_owned(),
                ),
            ]);
            for seconds in [0, -1] {
                fs::write(files.operator(), format!("[storage]\nbackend = \"object\"\n[storage.object]\nendpoint = \"https://acct.example.com\"\nbucket = \"docs\"\npollSeconds = {seconds}\n")).unwrap();
                assert_eq!(
                    files.disk().unwrap().storage.poll_seconds,
                    PlainbaseConfig::DEFAULT_S3_POLL_SECONDS
                );
            }
        }

        #[test]
        fn a_roots_block_parses_in_origin_line_order_with_the_name_tiebreak_inside_the_native_image()
         {
            let files = Files::new();
            let converted = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/config-loader/root-order.toml"
            ));
            fs::write(files.operator(), converted).unwrap();
            let config = files.disk().unwrap();
            assert_eq!(config.roots.origin, RootsOrigin::Explicit);
            assert_eq!(root_names(&config), ["docs", "alpha", "zeta"]);
            let (docs, extras) = converted.split_once("[roots.alpha]").unwrap();
            let (alpha, zeta) = extras.split_once("[roots.zeta]").unwrap();
            fs::write(
                files.operator(),
                format!("{docs}[roots.zeta]{zeta}\n[roots.alpha]{alpha}"),
            )
            .unwrap();
            assert_eq!(
                root_names(&files.disk().unwrap()),
                ["docs", "zeta", "alpha"]
            );
        }

        #[test]
        fn a_symlinked_duplicate_root_is_refused_inside_the_native_image() {
            let files = Files::new();
            let docs = files.base.join("docs");
            let link = files.base.join("docs-link");
            fs::create_dir(&docs).unwrap();
            symlink(&docs, &link).unwrap();
            fs::write(
                files.operator(),
                format!(
                    "[roots.docs]\npath = {:?}\n[roots.twin]\npath = {:?}",
                    text(&docs),
                    text(&link)
                ),
            )
            .unwrap();
            let config = files.disk().unwrap();
            let failure = ConfigBootInspector::require_content_dir(&config).unwrap_err();
            assert!(
                failure
                    .to_string()
                    .contains("resolve to the same directory")
            );
        }

        #[test]
        fn discussion_boolean_decoding_preserves_independent_defaults_in_native() {
            let files = Files::new();
            for (value, expected) in [("false", false), ("true", true)] {
                fs::write(files.operator(), format!("[roots.docs]\npath = \"/roots/docs\"\n[roots.extra]\npath = \"/roots/extra\"\ndiscussionsEnabled = {value}")).unwrap();
                let config = files.disk().unwrap();
                assert!(config.roots.primary().discussions_enabled);
                assert_eq!(
                    config.roots.extras().next().unwrap().discussions_enabled,
                    expected
                );
            }
            for (value, found) in [
                ("0", "INTEGER"),
                ("1", "INTEGER"),
                ("\" TrUe \"", "STRING"),
                ("\"yes\"", "STRING"),
                ("[]", "LIST"),
            ] {
                fs::write(
                    files.operator(),
                    format!("[roots.docs]\npath = \"/roots/docs\"\ndiscussionsEnabled = {value}"),
                )
                .unwrap();
                assert!(
                    matches!(files.disk(), Err(ConfigLoadError::Decode(DecoderInputError::WrongType { path, expected: "BOOLEAN", found: ty, .. })) if path == "roots.docs.discussionsEnabled" && ty == found)
                );
            }
        }

        struct Home {
            _temp: TempDir,
            base: PathBuf,
            home: PathBuf,
            data: PathBuf,
            old: PathBuf,
            env: IndexMap<String, String>,
        }

        impl Home {
            fn new() -> Self {
                let temp = tempfile::tempdir().unwrap();
                let base = temp.path().to_owned();
                let home = base.join("disposable home ü");
                Self {
                    _temp: temp,
                    data: home.join(".plainbase"),
                    old: base.join("data"),
                    env: IndexMap::from([("HOME".to_owned(), text(&home))]),
                    base,
                    home,
                }
            }

            fn select(&self) -> Result<PathBuf, ConfigLoadError> {
                ConfigLoader::data_dir_from(&self.env, &self.base, &self.base)
            }

            fn disk(&self) -> Result<PlainbaseConfig, ConfigLoadError> {
                ConfigLoader::from_env_and_file(&self.env, &self.base, &self.base)
            }
        }

        #[test]
        fn absent_data_dir_selects_home_dot_plainbase_without_creating_it() {
            let home = Home::new();
            assert_eq!(
                ConfigLoader::from_env(&home.env, &home.base)
                    .unwrap()
                    .data_dir,
                home.data
            );
            assert_eq!(home.select().unwrap(), home.data);
            assert!(!home.home.exists());
        }

        #[test]
        fn explicit_paths_preserve_spelling_semantics_without_consulting_home() {
            let home = Home::new();
            for (explicit, expected) in [
                (
                    text(&home.base.join("state ü ")),
                    home.base.join("state ü "),
                ),
                (
                    "relative state/../state ü ".to_owned(),
                    home.base.join("state ü "),
                ),
                ("~/literal".to_owned(), home.base.join("~/literal")),
            ] {
                for mut env in [
                    IndexMap::new(),
                    IndexMap::from([("HOME".to_owned(), "bad\0home".to_owned())]),
                ] {
                    env.insert("DATA_DIR".to_owned(), explicit.clone());
                    assert_eq!(
                        ConfigLoader::from_env(&env, &home.base).unwrap().data_dir,
                        expected
                    );
                    assert_eq!(
                        ConfigLoader::data_dir_from(&env, &home.base, &home.base).unwrap(),
                        expected
                    );
                }
            }
            for (raw, expected) in [
                ("/".to_owned(), PathBuf::from("/.plainbase")),
                (
                    format!("{}/", text(&home.base)),
                    home.base.join(".plainbase"),
                ),
            ] {
                let env = IndexMap::from([("HOME".to_owned(), raw)]);
                assert_eq!(
                    ConfigLoader::data_dir_from(&env, &home.base, &home.base).unwrap(),
                    expected
                );
            }
        }

        #[test]
        fn missing_blank_relative_or_invalid_home_and_blank_data_dir_refuse_with_keys() {
            let home = Home::new();
            for raw in [
                None,
                Some(""),
                Some("  "),
                Some("relative"),
                Some(" /relative"),
                Some("bad\0home"),
            ] {
                let env = raw
                    .map(|raw| IndexMap::from([("HOME".to_owned(), raw.to_owned())]))
                    .unwrap_or_default();
                let error = ConfigLoader::data_dir_from(&env, &home.base, &home.base).unwrap_err();
                assert!(matches!(
                    error,
                    ConfigLoadError::Paths(StatePathsError::InvalidHome)
                ));
                assert!(error.to_string().contains("HOME"));
                assert!(error.to_string().contains("absolute DATA_DIR"));
            }
            for blank in ["", " \t ", "\u{001c}"] {
                let mut env = home.env.clone();
                env.insert("DATA_DIR".to_owned(), blank.to_owned());
                let error = ConfigLoader::from_env(&env, &home.base).unwrap_err();
                assert!(matches!(
                    error,
                    DecoderInputError::Path(StatePathsError::BlankDataDir)
                ));
                assert!(error.to_string().contains("DATA_DIR"));
            }
            assert!(!home.home.exists());
        }

        fn assert_legacy_refusal(error: ConfigLoadError, old: &Path, selected: &Path) {
            assert!(matches!(error, ConfigLoadError::LegacyState(_)));
            let message = error.to_string();
            assert!(message.contains(path_text(old).as_ref()));
            assert!(message.contains(path_text(selected).as_ref()));
            assert!(message.contains("Set an explicit absolute DATA_DIR"));
            assert!(message.contains("offline migration guide at https://github.com/luinstra/plainbase/blob/main/docs/operating-plainbase.md#offline-migration-to-the-home-directory."));
        }

        #[test]
        fn each_durable_marker_refuses_without_reading_contents_or_creating_state() {
            let home = Home::new();
            fs::create_dir(&home.old).unwrap();
            for marker in [
                "plainbase.db",
                "plainbase.db-wal",
                "plainbase.db-shm",
                "plainbase.conf",
                "roots.conf",
                "roots.conf.bak",
                "custom.css",
                "themes",
                "plainbase.toml",
                "roots.toml",
                "roots.toml.bak",
            ] {
                let entry = home.old.join(marker);
                fs::create_dir(&entry).unwrap();
                assert_legacy_refusal(home.select().unwrap_err(), &home.old, &home.data);
                assert!(!home.home.exists());
                let entries = fs::read_dir(&home.old)
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name())
                    .collect::<Vec<_>>();
                assert_eq!(entries, [marker]);
                fs::remove_dir(entry).unwrap();
            }
            fs::create_dir(&home.home).unwrap();
            let destination_cwd = home.base.join("destination-cwd");
            fs::create_dir_all(destination_cwd.join("data")).unwrap();
            for (cwd, bytes) in [
                (home.base.as_path(), "preserve legacy"),
                (destination_cwd.as_path(), "writer-owned legacy marker"),
            ] {
                let old = cwd.join("data");
                let operator_marker = old.join(LEGACY_OPERATOR_FILE);
                let select = || ConfigLoader::data_dir_from(&home.env, cwd, cwd);
                assert_eq!(select().unwrap(), home.data);
                fs::write(&operator_marker, bytes).unwrap();
                assert_legacy_refusal(select().unwrap_err(), &old, &home.data);
                assert!(!home.data.exists());
                assert_eq!(fs::read_to_string(&operator_marker).unwrap(), bytes);
                fs::remove_file(&operator_marker).unwrap();
            }
        }

        #[test]
        fn both_populated_directories_refuse_but_explicit_override_bypasses_legacy() {
            let mut home = Home::new();
            fs::create_dir_all(&home.data).unwrap();
            fs::create_dir(&home.old).unwrap();
            fs::write(home.data.join(OPERATOR_FILE), "host = \"127.0.0.2\"").unwrap();
            assert_eq!(home.disk().unwrap().host, "127.0.0.2");
            let legacy = home.old.join(LEGACY_OPERATOR_FILE);
            for bytes in ["malformed = {", "writer-owned legacy marker"] {
                fs::write(&legacy, bytes).unwrap();
                assert_legacy_refusal(home.disk().unwrap_err(), &home.old, &home.data);
                let error = ConfigLoader::from_env_and_candidate_roots(
                    None, &home.env, &home.base, &home.base,
                )
                .unwrap_err();
                assert_legacy_refusal(error, &home.old, &home.data);
                assert_eq!(fs::read_to_string(&legacy).unwrap(), bytes);
            }
            assert_eq!(
                ConfigLoader::from_env(&home.env, &home.base).unwrap().host,
                PlainbaseConfig::DEFAULT_HOST
            );
            home.env.insert("DATA_DIR".to_owned(), text(&home.data));
            let explicit = home.disk().unwrap();
            assert_eq!(explicit.data_dir, home.data);
            assert_eq!(explicit.host, "127.0.0.2");
            for marker in [
                plainbase_fs::Marker::DataDir.file_name(),
                plainbase_fs::Marker::Roots.file_name(),
                "plainbase.db",
            ] {
                assert!(!home.data.join(marker).exists());
            }
        }

        #[test]
        fn empty_unrelated_cache_only_and_regular_file_data_do_not_count() {
            let home = Home::new();
            assert_eq!(home.select().unwrap(), home.data);
            fs::create_dir(&home.old).unwrap();
            assert_eq!(home.select().unwrap(), home.data);
            for name in [
                "search.db",
                "discussions.db",
                "mirror",
                "mirror-state",
                "runtime",
                "unrelated",
            ] {
                fs::write(home.old.join(name), []).unwrap();
            }
            assert_eq!(home.disk().unwrap().data_dir, home.data);
            fs::remove_dir_all(&home.old).unwrap();
            fs::write(&home.old, "ordinary file").unwrap();
            assert_eq!(home.select().unwrap(), home.data);
            assert!(!home.home.exists());
        }

        #[test]
        fn symlink_aliases_prove_identity_and_dangling_data_or_marker_links_refuse() {
            let home = Home::new();
            fs::create_dir_all(&home.data).unwrap();
            fs::write(home.data.join("custom.css"), "/* theme */").unwrap();
            symlink(&home.data, &home.old).unwrap();
            assert_eq!(home.disk().unwrap().data_dir, home.data);
            fs::remove_file(&home.old).unwrap();
            symlink(home.base.join("missing"), &home.old).unwrap();
            assert_legacy_refusal(home.select().unwrap_err(), &home.old, &home.data);
            fs::remove_file(&home.old).unwrap();
            fs::create_dir(&home.old).unwrap();
            for marker in ["plainbase.db", "plainbase.toml", "roots.toml.bak"] {
                let link = home.old.join(marker);
                symlink(home.base.join("missing-marker"), &link).unwrap();
                assert_legacy_refusal(home.select().unwrap_err(), &home.old, &home.data);
                assert!(link.symlink_metadata().unwrap().is_symlink());
                fs::remove_file(link).unwrap();
            }
        }

        #[test]
        fn target_symlink_to_old_data_permits_proven_same_directory() {
            let home = Home::new();
            fs::create_dir(&home.old).unwrap();
            fs::write(home.old.join("custom.css"), "/* theme */").unwrap();
            fs::create_dir(&home.home).unwrap();
            symlink(&home.old, &home.data).unwrap();
            assert_eq!(home.select().unwrap(), home.data);
        }

        fn permission_case(marker_lookup: bool) {
            let home = Home::new();
            let probe = home.base.join("probe");
            let old = probe.join("data");
            let marker = old.join("plainbase.db");
            fs::create_dir_all(&old).unwrap();
            fs::write(&marker, "not opened").unwrap();
            let (restricted, inspected) = if marker_lookup {
                (&old, &marker)
            } else {
                (&probe, &old)
            };
            let original = restricted.metadata().unwrap().permissions();
            fs::set_permissions(restricted, fs::Permissions::from_mode(0o000)).unwrap();
            let inspection = inspected.symlink_metadata();
            let implicit = ConfigLoader::data_dir_from(&home.env, &probe, &home.base);
            let explicit = home.base.join("explicit");
            let mut env = home.env.clone();
            env.insert("DATA_DIR".to_owned(), text(&explicit));
            let bypass = ConfigLoader::data_dir_from(&env, &probe, &home.base);
            fs::set_permissions(restricted, original).unwrap();
            if inspection.is_ok() {
                // Privileged test users can still read metadata after dropping all mode bits.
                eprintln!("permission drop did not prevent metadata inspection");
                return;
            }
            let error = implicit.unwrap_err();
            assert!(
                error
                    .to_string()
                    .starts_with("Cannot inspect legacy directory/markers.")
            );
            assert_legacy_refusal(error, &old, &home.data);
            assert_eq!(bypass.unwrap(), explicit);
            assert!(!home.home.exists());
            assert!(!explicit.exists());
        }

        #[test]
        fn uninspectable_legacy_directory_refuses_and_explicit_data_dir_bypasses_it() {
            permission_case(false);
        }

        #[test]
        fn uninspectable_marker_lookup_refuses_and_explicit_data_dir_bypasses_it() {
            permission_case(true);
        }

        #[test]
        fn home_layered_and_candidate_config_retain_includes_precedence_and_cwd_paths() {
            let mut home = Home::new();
            let cwd = home.base.join("launch");
            fs::create_dir(&cwd).unwrap();
            fs::create_dir_all(&home.data).unwrap();
            fs::write(
                home.data.join("included.conf"),
                "host = \"127.0.0.9\"\nport = 8999",
            )
            .unwrap();
            fs::write(home.data.join(OPERATOR_FILE), "host = \"127.0.0.2\"\nport = 8123\ncontentDir = \"relative-content\"\ndataDir = \"/ignored\"\nmaxAssetBytes = 12345\nmaxWriteBodyBytes = 12345").unwrap();
            let file = ConfigLoader::from_env_and_file(&home.env, &home.base, &cwd).unwrap();
            assert_eq!(file.data_dir, home.data);
            assert_eq!(file.host, "127.0.0.2");
            assert_eq!(file.port, 8123);
            assert_eq!(file.max_asset_bytes, 12345);
            assert_eq!(file.content_dir, cwd.join("relative-content"));

            let candidate = "[roots.notes]\npath = \"relative-notes\"";
            let mut overrides = home.env.clone();
            overrides.insert("PLAINBASE_HOST".to_owned(), "127.0.0.3".to_owned());
            overrides.insert("CONTENT_DIR".to_owned(), "env-content".to_owned());
            let loaded = ConfigLoader::from_env_and_candidate_roots(
                Some(candidate),
                &overrides,
                &home.base,
                &cwd,
            )
            .unwrap();
            assert_eq!(loaded.data_dir, home.data);
            assert_eq!(loaded.host, "127.0.0.3");
            assert_eq!(loaded.content_dir, cwd.join("env-content"));
            assert_eq!(
                loaded.roots.extras().next().unwrap().local_path(),
                Some(cwd.join("relative-notes").as_path())
            );
            assert_eq!(
                ConfigLoader::from_env(&home.env, &cwd).unwrap().content_dir,
                cwd.join("content")
            );
            home.env
                .insert("DATA_DIR".to_owned(), "relative-state".to_owned());
            assert_eq!(
                ConfigLoader::data_dir_from(&home.env, &home.base, &cwd).unwrap(),
                cwd.join("relative-state")
            );
        }

        #[test]
        fn home_managed_backup_evidence_still_refuses_missing_or_damaged_roots() {
            let home = Home::new();
            fs::create_dir_all(&home.data).unwrap();
            let live = home.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
            let backup = ManagedRootsFile::backup_path(&live).unwrap();
            let backup_text = "[roots.notes]\npath = \"/notes\"";
            fs::write(&backup, backup_text).unwrap();
            for managed in [None, Some("[roots.")] {
                if let Some(managed) = managed {
                    fs::write(&live, managed).unwrap();
                }
                let error = home.disk().unwrap_err();
                assert!(matches!(
                    error,
                    ConfigLoadError::Managed(ManagedRootsLoadError::Refused { .. })
                ));
                assert!(error.to_string().contains("machine-managed roots file"));
                assert!(error.to_string().contains(if managed.is_some() {
                    "does not parse"
                } else {
                    "MISSING"
                }));
                assert_eq!(fs::read_to_string(&backup).unwrap(), backup_text);
            }
        }

        #[test]
        fn path_only_apis_observe_legacy_but_leave_selected_configuration_unchecked() {
            let home = Home::new();
            fs::create_dir_all(&home.data).unwrap();
            let operator = home.data.join(OPERATOR_FILE);
            let managed = home.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
            let backup = ManagedRootsFile::backup_path(&managed).unwrap();
            fs::write(&operator, "port = [").unwrap();
            fs::create_dir(&managed).unwrap();
            fs::write(backup, "[roots]\n").unwrap();
            let observe = || ConfigLoader::observe_state_paths(&home.env, &home.base, &home.base);
            assert_eq!(home.select().unwrap(), home.data);
            let paths = observe().unwrap();
            assert_eq!(paths.data_dir, home.data);
            assert_eq!(paths.invocation_cwd, home.base);
            assert_eq!(paths.source, StatePathSource::HomeEnv);
            assert_eq!(paths.path_mode(), "implicit_home");
            assert!(matches!(
                home.disk(),
                Err(ConfigLoadError::Toml(TomlParseError::Syntax { .. }))
            ));
            fs::remove_file(&operator).unwrap();
            fs::create_dir(&operator).unwrap();
            assert_eq!(home.select().unwrap(), home.data);
            assert_eq!(observe().unwrap(), paths);
            assert!(
                matches!(home.disk(), Err(ConfigLoadError::NonRegularOperator { path }) if path == operator)
            );
            fs::create_dir(&home.old).unwrap();
            symlink(home.base.join("missing-theme"), home.old.join("themes")).unwrap();
            assert_legacy_refusal(home.select().unwrap_err(), &home.old, &home.data);
            assert_legacy_refusal(observe().unwrap_err(), &home.old, &home.data);
        }

        #[test]
        fn ordinary_fresh_home_diagnostics_and_explicit_legacy_preflight_do_not_acquire_provisioning_permission_policy()
         {
            let home = Home::new();
            fs::create_dir_all(&home.data).unwrap();
            let identity = home.data.metadata().unwrap().ino();
            for mode in [0o770, 0o777, 0o720] {
                fs::set_permissions(&home.data, fs::Permissions::from_mode(mode)).unwrap();
                let mut explicit = home.env.clone();
                explicit.insert("DATA_DIR".to_owned(), text(&home.data));
                let paths =
                    ConfigLoader::observe_state_paths(&explicit, &home.base, &home.base).unwrap();
                assert_eq!(paths.data_dir, home.data);
                assert_eq!(paths.source, StatePathSource::DataDirEnv);
                let metadata = home.data.metadata().unwrap();
                assert_eq!(metadata.permissions().mode() & 0o777, mode);
                assert_eq!(metadata.ino(), identity);
                assert_eq!(fs::read_dir(&home.data).unwrap().count(), 0);
            }
        }

        #[test]
        fn command_prints_typed_refusals_and_returns_no_config() {
            let mut files = Files::new();
            let mut lines = Vec::new();
            let operator = files.operator();
            let config =
                ConfigLoader::load_for_command("root", |line| lines.push(line), || files.disk())
                    .unwrap();
            assert!(config.is_some());
            assert!(lines.is_empty());

            fs::write(&operator, "port = [").unwrap();
            let syntax = files.disk().unwrap_err();
            assert!(matches!(
                syntax,
                ConfigLoadError::Toml(TomlParseError::Syntax { .. })
            ));
            assert!(
                ConfigLoader::load_for_command("root", |line| lines.push(line), || files.disk())
                    .unwrap()
                    .is_none()
            );
            fs::write(&operator, "port = \"8080\"").unwrap();
            let decode = files.disk().unwrap_err();
            assert!(matches!(
                decode,
                ConfigLoadError::Decode(DecoderInputError::WrongType { .. })
            ));
            assert!(
                ConfigLoader::load_for_command("adopt", |line| lines.push(line), || files.disk())
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                lines,
                [format!("root: {syntax}"), format!("adopt: {decode}")]
            );

            let bad_dir = files.base.join("regular-file-as-data");
            fs::write(&bad_dir, []).unwrap();
            files.env.insert("DATA_DIR".to_owned(), text(&bad_dir));
            let mut lines = Vec::new();
            assert!(
                ConfigLoader::load_for_command("root", |line| lines.push(line), || files.disk())
                    .unwrap()
                    .is_none()
            );
            assert_one_unreadable_line(&lines, &bad_dir.join(OPERATOR_FILE));
        }

        #[test]
        fn command_propagates_parser_thread_failures_without_output() {
            let origin = PathBuf::from(OPERATOR_FILE);
            let mut lines = Vec::new();
            let result = ConfigLoader::load_for_command(
                "root",
                |line| lines.push(line),
                || {
                    Err(TomlParseError::Spawn {
                        path: origin.clone(),
                        source: io::Error::other("no thread"),
                    }
                    .into())
                },
            );
            assert!(
                matches!(
                    &result,
                    Err(ConfigLoadError::Toml(TomlParseError::Spawn { path, .. })) if path == &origin
                ),
                "{result:?}"
            );
            assert!(lines.is_empty(), "{lines:?}");
        }

        #[test]
        fn command_prints_managed_roots_read_failure_and_returns_no_config() {
            let files = Files::new();
            let managed = files.managed();
            fs::write(&managed, "[roots]\n").unwrap();
            let original = managed.metadata().unwrap().permissions();
            fs::set_permissions(&managed, fs::Permissions::from_mode(0o000)).unwrap();
            let disk = files.disk();
            let mut lines = Vec::new();
            let result =
                ConfigLoader::load_for_command("root", |line| lines.push(line), || files.disk());
            fs::set_permissions(&managed, original).unwrap();

            let Err(error) = disk else {
                eprintln!("permission drop did not prevent reading the managed roots file");
                return;
            };
            assert!(matches!(
                &error,
                ConfigLoadError::Managed(ManagedRootsLoadError::Io { path, source })
                    if path == &managed && source.kind() == io::ErrorKind::PermissionDenied
            ));
            assert!(result.unwrap().is_none());
            assert_eq!(lines, [format!("root: {error}")]);
            assert_one_unreadable_line(&lines, &managed);
        }

        fn assert_one_unreadable_line(lines: &[String], path: &Path) {
            let prefix = format!("root: {} cannot be read: ", text(path));
            assert!(
                matches!(lines, [line] if line.starts_with(&prefix)),
                "{lines:?}"
            );
        }

        #[test]
        fn command_prints_operator_read_failure_and_returns_no_config() {
            let files = Files::new();
            let operator = files.operator();
            fs::write(&operator, HOST_TOML).unwrap();
            let original = operator.metadata().unwrap().permissions();
            fs::set_permissions(&operator, fs::Permissions::from_mode(0o000)).unwrap();
            let disk = files.disk();
            let mut lines = Vec::new();
            let result =
                ConfigLoader::load_for_command("root", |line| lines.push(line), || files.disk());
            fs::set_permissions(&operator, original).unwrap();

            let Err(error) = disk else {
                eprintln!("permission drop did not prevent reading the operator file");
                return;
            };
            assert!(matches!(
                &error,
                ConfigLoadError::OperatorRead { path, source }
                    if path == &operator && source.kind() == io::ErrorKind::PermissionDenied
            ));
            assert!(result.unwrap().is_none());
            assert_one_unreadable_line(&lines, &operator);
        }

        #[test]
        fn command_prints_unsearchable_data_dir_and_returns_no_config() {
            let files = Files::new();
            let original = files.data.metadata().unwrap().permissions();
            fs::set_permissions(&files.data, fs::Permissions::from_mode(0o600)).unwrap();
            let disk = files.disk();
            let mut lines = Vec::new();
            let result =
                ConfigLoader::load_for_command("root", |line| lines.push(line), || files.disk());
            fs::set_permissions(&files.data, original).unwrap();

            let Err(error) = disk else {
                eprintln!("permission drop did not prevent inspecting the state directory");
                return;
            };
            assert!(matches!(
                &error,
                ConfigLoadError::OperatorProbe { path, source }
                    if path == &files.operator() && source.kind() == io::ErrorKind::PermissionDenied
            ));
            assert!(result.unwrap().is_none());
            assert_one_unreadable_line(&lines, &files.operator());
        }

        #[test]
        fn command_prints_uninspectable_backup_links_and_returns_no_config() {
            for backup_name in ["roots.toml.bak", "roots.conf.bak"] {
                for live in [None, Some("[roots]\n")] {
                    let files = Files::new();
                    if let Some(live) = live {
                        fs::write(files.managed(), live).unwrap();
                    }
                    let locked = files.base.join("locked");
                    fs::create_dir(&locked).unwrap();
                    fs::write(locked.join("saved"), "[roots]\n").unwrap();
                    let backup = files.data.join(backup_name);
                    symlink(locked.join("saved"), &backup).unwrap();
                    let original = locked.metadata().unwrap().permissions();
                    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
                    let inspection = backup.metadata();
                    let disk = files.disk();
                    let mut lines = Vec::new();
                    let result = ConfigLoader::load_for_command(
                        "root",
                        |line| lines.push(line),
                        || files.disk(),
                    );
                    fs::set_permissions(&locked, original).unwrap();

                    if inspection.is_ok() {
                        eprintln!("permission drop did not prevent following the backup link");
                        return;
                    }
                    let Err(error) = disk else {
                        panic!("{backup_name} with live {live:?} loaded a configuration");
                    };
                    assert!(
                        matches!(
                            &error,
                            ConfigLoadError::Managed(ManagedRootsLoadError::Io { path, source })
                                if path == &backup && source.kind() == io::ErrorKind::PermissionDenied
                        ),
                        "{error}"
                    );
                    assert!(result.unwrap().is_none());
                    assert_one_unreadable_line(&lines, &backup);
                }
            }
        }

        fn assert_unsearchable_link_target_cannot_be_read(name: &str) {
            let files = Files::new();
            let locked = files.base.join("locked");
            fs::create_dir(&locked).unwrap();
            fs::write(locked.join("target"), "").unwrap();
            let entry = files.data.join(name);
            symlink(locked.join("target"), &entry).unwrap();
            let original = locked.metadata().unwrap().permissions();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
            let inspection = entry.metadata();
            let disk = files.disk();
            let mut lines = Vec::new();
            let result =
                ConfigLoader::load_for_command("root", |line| lines.push(line), || files.disk());
            fs::set_permissions(&locked, original).unwrap();

            if inspection.is_ok() {
                eprintln!("permission drop did not prevent following the {name} link");
                return;
            }
            assert!(result.unwrap().is_none());
            assert_one_unreadable_line(&lines, &entry);
            assert!(
                matches!(
                    &disk,
                    Err(ConfigLoadError::OperatorProbe { path, source }
                        | ConfigLoadError::Managed(ManagedRootsLoadError::Io { path, source }))
                        if path == &entry && source.kind() == io::ErrorKind::PermissionDenied
                ),
                "{disk:?}"
            );
        }

        #[test]
        fn command_prints_unsearchable_operator_link_target_and_returns_no_config() {
            assert_unsearchable_link_target_cannot_be_read(OPERATOR_FILE);
        }

        #[test]
        fn command_prints_unsearchable_managed_link_target_and_returns_no_config() {
            assert_unsearchable_link_target_cannot_be_read(PlainbaseConfig::MANAGED_ROOTS_FILE);
        }

        #[test]
        fn command_prints_unsearchable_legacy_managed_link_target_and_returns_no_config() {
            assert_unsearchable_link_target_cannot_be_read(
                PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE,
            );
        }
    }

    mod managed_roots {
        use std::os::unix::fs::symlink;

        use tempfile::TempDir;

        use super::*;
        use crate::{
            ConfigBootInspector, ConfigDecoder, ConfigSources, DecoderInputError, RootsOrigin,
        };

        const REFUSALS: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/managed-roots/roots-refusals.tsv"
        ));
        const INSPECTOR_MESSAGES: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/boot-inspector/messages.tsv"
        ));
        const EMPTY_ROOTS: &[u8] = b"[roots]\n";

        struct Files {
            _temp: TempDir,
            base: PathBuf,
            data: PathBuf,
            live: PathBuf,
            backup: PathBuf,
            legacy: PathBuf,
            legacy_backup: PathBuf,
            content: PathBuf,
        }

        impl Files {
            fn new(backup: bool, legacy: bool, legacy_backup: bool) -> Self {
                let temp = tempfile::tempdir().unwrap();
                let base = temp.path().canonicalize().unwrap();
                let data = base.join("data");
                let content = base.join("content");
                for dir in [&data, &content] {
                    fs::create_dir(dir).unwrap();
                }
                let files = Self {
                    _temp: temp,
                    live: data.join("roots.toml"),
                    backup: data.join("roots.toml.bak"),
                    legacy: data.join("roots.conf"),
                    legacy_backup: data.join("roots.conf.bak"),
                    base,
                    data,
                    content,
                };
                if backup {
                    files.write_toml(&files.backup, "toml-backup");
                }
                if legacy {
                    fs::write(&files.legacy, files.legacy_text("legacy-live")).unwrap();
                }
                if legacy_backup {
                    fs::write(&files.legacy_backup, files.legacy_text("legacy-saved")).unwrap();
                }
                files
            }

            fn root_path(&self, name: &str) -> PathBuf {
                self.base.join(name)
            }

            fn write_toml(&self, path: &Path, name: &str) {
                let root = self.root_path(name);
                fs::create_dir_all(&root).unwrap();
                fs::write(
                    path,
                    format!("[roots.{name}]\npath = '{0}'\n", root.display()),
                )
                .unwrap();
            }

            fn legacy_text(&self, name: &str) -> String {
                format!(
                    "roots.{name}.path = \"{}\"\n",
                    self.root_path(name).display()
                )
            }

            fn convert_legacy(&self, name: &str) {
                // These fixtures each have one literal path, which an operator can copy into TOML.
                assert_eq!(
                    fs::read_to_string(&self.legacy).unwrap(),
                    self.legacy_text(name)
                );
                self.write_toml(&self.live, name);
            }

            fn snapshot(&self) -> [Entry; 4] {
                [&self.live, &self.backup, &self.legacy, &self.legacy_backup]
                    .map(|path| Entry::read(path))
            }

            fn message(&self, template: &str) -> String {
                template
                    .replace("{T}", self.live.to_str().unwrap())
                    .replace("{B}", self.backup.to_str().unwrap())
                    .replace("{L}", self.legacy.to_str().unwrap())
                    .replace("{LB}", self.legacy_backup.to_str().unwrap())
                    .replace(
                        "{DETAIL}",
                        &format!("{}:2:9: invalid TOML", self.live.display()),
                    )
            }

            fn decode(&self, tree: TomlTree) -> Result<PlainbaseConfig, DecoderInputError> {
                let env = IndexMap::from([
                    ("CONTENT_DIR".into(), self.content.to_str().unwrap().into()),
                    ("DATA_DIR".into(), self.data.to_str().unwrap().into()),
                ]);
                let operator = TomlTree::parse(&self.data.join("plainbase.toml"), b"").unwrap();
                ConfigDecoder::decode(&env, &ConfigSources::new(operator, tree), &self.base)
                    .map(|decoded| decoded.config)
            }

            fn assert_refused(&self, expected: &str) {
                let before = self.snapshot();
                let error = load_managed_roots(&self.data).unwrap_err();
                assert!(matches!(error, ManagedRootsLoadError::Refused { .. }));
                assert_eq!(error.to_string(), expected);
                assert_redacted(&error);
                assert_eq!(self.snapshot(), before);
            }

            fn assert_loaded(&self, extra: Option<&str>, legacy_warn: bool, backup_warn: bool) {
                let before = self.snapshot();
                let ManagedRootsInput { tree, warnings } = load_managed_roots(&self.data).unwrap();
                let config = self.decode(tree).unwrap();
                let roots = config.roots.list();
                assert_eq!(roots.len(), 1 + usize::from(extra.is_some()));
                assert_eq!(config.roots.primary().name.value(), "docs");
                assert_eq!(
                    config.roots.primary().local_path(),
                    Some(self.content.as_path())
                );
                assert!(!config.roots.primary_declared);
                if let Some(name) = extra {
                    assert_eq!(config.roots.origin, RootsOrigin::Explicit);
                    assert_eq!(roots[1].name.value(), name);
                    assert_eq!(roots[1].local_path(), Some(self.root_path(name).as_path()));
                } else {
                    assert_eq!(config.roots.origin, RootsOrigin::Synthesized);
                    assert!(config.roots.managed.is_empty());
                }
                let expected_legacy = legacy_warn
                    .then(|| self.message("Ignoring {L} because {T} is present."))
                    .into_iter()
                    .collect::<Vec<_>>();
                assert_eq!(warnings, expected_legacy);
                let expected_backup = backup_warn
                    .then(|| {
                        INSPECTOR_MESSAGES
                            .lines()
                            .find_map(|row| row.strip_prefix("backup\t"))
                            .unwrap()
                            .replace("@data@", self.data.to_str().unwrap())
                    })
                    .into_iter()
                    .collect::<Vec<_>>();
                assert_eq!(
                    ConfigBootInspector::roots_warnings(&config).unwrap(),
                    expected_backup
                );
                assert_eq!(self.snapshot(), before);
            }

            fn assert_reset(&self, legacy_warn: bool, backup_warn: bool) {
                let [_, backup, legacy, legacy_backup] = self.snapshot();
                fs::write(&self.live, EMPTY_ROOTS).unwrap();
                self.assert_loaded(None, legacy_warn, backup_warn);
                assert_eq!(
                    self.snapshot(),
                    [
                        Entry::Regular(EMPTY_ROOTS.to_vec()),
                        backup,
                        legacy,
                        legacy_backup
                    ]
                );
            }
        }

        #[derive(Debug, PartialEq, Eq)]
        enum Entry {
            Absent,
            Regular(Vec<u8>),
            Directory(Vec<std::ffi::OsString>),
            Link(PathBuf),
            Special,
        }

        impl Entry {
            fn read(path: &Path) -> Self {
                match fs::symlink_metadata(path) {
                    Ok(meta) if meta.is_symlink() => Self::Link(fs::read_link(path).unwrap()),
                    Ok(meta) if meta.is_file() => Self::Regular(fs::read(path).unwrap()),
                    Ok(meta) if meta.is_dir() => {
                        let mut names: Vec<_> = fs::read_dir(path)
                            .unwrap()
                            .map(|entry| entry.unwrap().file_name())
                            .collect();
                        names.sort_unstable();
                        Self::Directory(names)
                    }
                    Ok(_) => Self::Special,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Self::Absent,
                    Err(error) => panic!("could not snapshot {}: {error}", path.display()),
                }
            }
        }

        struct RefusalCase<'a> {
            name: &'a str,
            backup: bool,
            legacy: bool,
            legacy_backup: bool,
            fault: &'a str,
            message: &'a str,
        }

        impl RefusalCase<'_> {
            fn install_fault(&self, live: &Path) {
                match self.fault {
                    "parse" => fs::write(live, format!("[roots]\nentry = @{SECRET}\n")).unwrap(),
                    "no_roots" => fs::write(live, b"").unwrap(),
                    "legacy" | "Missing" => {}
                    value => panic!("unexpected managed roots fault {value}"),
                }
            }
        }

        fn refusal_cases() -> impl Iterator<Item = RefusalCase<'static>> {
            assert_eq!(REFUSALS.lines().count(), 24);
            REFUSALS.lines().skip(1).map(|row| {
                let [live, backup, legacy, legacy_backup, fault, name, message]: [&str; 7] =
                    row.split('\t').collect::<Vec<_>>().try_into().unwrap();
                assert_eq!(live == "X", matches!(fault, "parse" | "no_roots"));
                RefusalCase {
                    name,
                    backup: backup == "1",
                    legacy: legacy == "1",
                    legacy_backup: legacy_backup == "1",
                    fault,
                    message,
                }
            })
        }

        fn assert_reset_row(name: &str, faults: &[&str]) {
            let cases: Vec<_> = refusal_cases().filter(|case| case.name == name).collect();
            assert_eq!(
                cases.iter().map(|case| case.fault).collect::<Vec<_>>(),
                faults
            );
            for case in cases {
                let files = Files::new(case.backup, case.legacy, case.legacy_backup);
                case.install_fault(&files.live);
                files.assert_refused(&files.message(case.message));
                files.assert_reset(case.legacy, case.backup);
            }
        }

        macro_rules! reset_tests {
            ($($name:ident : $($fault:literal),+;)*) => {
                $(
                    #[test]
                    fn $name() {
                        assert_reset_row(stringify!($name), &[$($fault),+]);
                    }
                )*
            };
        }

        reset_tests! {
            reset_b: "legacy";
            reset_c0: "legacy";
            reset_c1: "legacy";
            reset_d: "Missing";
            reset_e: "Missing";
            reset_f0: "Missing";
            reset_f1: "Missing";
            reset_x000: "parse", "no_roots";
            reset_x001: "parse", "no_roots";
            reset_x010: "parse", "no_roots";
            reset_x011: "parse", "no_roots";
            reset_x100: "parse", "no_roots";
            reset_x101: "parse", "no_roots";
            reset_x110: "parse", "no_roots";
            reset_x111: "parse", "no_roots";
        }

        #[test]
        fn a() {
            let files = Files::new(false, false, false);
            let input = load_managed_roots(&files.data).unwrap();
            assert_eq!(input.tree.root().iter().len(), 0);
            files.assert_loaded(None, false, false);
        }

        fn assert_valid_row(backup: bool, legacy: bool) {
            for legacy_backup in [false, true] {
                let files = Files::new(backup, legacy, legacy_backup);
                files.write_toml(&files.live, "toml-live");
                files.assert_loaded(Some("toml-live"), legacy, backup);
            }
        }

        #[test]
        fn g() {
            assert_valid_row(false, false);
        }

        #[test]
        fn h() {
            assert_valid_row(false, true);
        }

        #[test]
        fn i() {
            assert_valid_row(true, false);
        }

        #[test]
        fn j() {
            assert_valid_row(true, true);
        }

        #[derive(Debug, Clone, Copy)]
        enum NonRegular {
            Directory,
            DirectoryLink,
            DanglingLink,
            DanglingLinkWithoutParent,
            DeviceLink,
            LinkThroughRegularFile,
            LinkToItself,
        }

        impl NonRegular {
            const ALL: [Self; 7] = [
                Self::Directory,
                Self::DirectoryLink,
                Self::DanglingLink,
                Self::DanglingLinkWithoutParent,
                Self::DeviceLink,
                Self::LinkThroughRegularFile,
                Self::LinkToItself,
            ];

            fn install(self, path: &Path, base: &Path) {
                match self {
                    Self::Directory => fs::create_dir(path).unwrap(),
                    Self::DirectoryLink => {
                        let target = base.join("directory");
                        fs::create_dir_all(&target).unwrap();
                        symlink(target, path).unwrap();
                    }
                    Self::DanglingLink => symlink(base.join("missing"), path).unwrap(),
                    Self::DanglingLinkWithoutParent => {
                        symlink(base.join("missing/target"), path).unwrap();
                    }
                    Self::DeviceLink => symlink("/dev/null", path).unwrap(),
                    Self::LinkThroughRegularFile => {
                        let file = base.join("regular-file");
                        fs::write(&file, "").unwrap();
                        symlink(file.join("target"), path).unwrap();
                    }
                    Self::LinkToItself => symlink(path, path).unwrap(),
                }
            }
        }

        #[derive(Debug, Clone, Copy)]
        enum Remedy {
            Reset,
            RestoreToml,
            ConvertLegacy,
            RestoreAndConvertLegacy,
        }

        fn non_regular_message(files: &Files, bad_path: &Path, case: &RefusalCase<'_>) -> String {
            let template = if bad_path == files.live {
                case.message
                    .strip_prefix("{T} is the machine-managed roots file and it carries no [roots] table (empty, or truncated). ")
                    .unwrap()
            } else {
                case.message
            };
            format!(
                "{} is not a regular file. Move it aside first. {}",
                bad_path.display(),
                files.message(template)
            )
        }

        fn follow_remedy(files: &Files, bad_path: &Path, case: &RefusalCase<'_>, remedy: Remedy) {
            files.assert_refused(&non_regular_message(files, bad_path, case));
            let aside = bad_path.with_extension("aside");
            let original = Entry::read(bad_path);
            fs::rename(bad_path, &aside).unwrap();
            let legacy_still_present = case.legacy && bad_path != files.legacy;
            match remedy {
                Remedy::Reset => files.assert_reset(legacy_still_present, case.backup),
                Remedy::RestoreToml => {
                    if case.backup {
                        fs::rename(&files.backup, &files.live).unwrap();
                    } else {
                        let external_backup = files.base.join("saved-roots.toml");
                        files.write_toml(&external_backup, "toml-backup");
                        fs::copy(&external_backup, &files.live).unwrap();
                    }
                    files.assert_loaded(Some("toml-backup"), legacy_still_present, false);
                }
                Remedy::ConvertLegacy => {
                    if !legacy_still_present {
                        fs::write(&files.legacy, files.legacy_text("legacy-live")).unwrap();
                    }
                    files.convert_legacy("legacy-live");
                    files.assert_loaded(Some("legacy-live"), true, case.backup);
                }
                Remedy::RestoreAndConvertLegacy => {
                    fs::rename(&files.legacy_backup, &files.legacy).unwrap();
                    files.convert_legacy("legacy-saved");
                    files.assert_loaded(Some("legacy-saved"), true, case.backup);
                }
            }
            assert_eq!(Entry::read(&aside), original, "{} {remedy:?}", case.name);
        }

        fn remedies(case: &RefusalCase<'_>) -> impl Iterator<Item = Remedy> {
            [
                Some(Remedy::Reset),
                (case.backup || case.fault == "no_roots").then_some(Remedy::RestoreToml),
                case.legacy.then_some(Remedy::ConvertLegacy),
                case.legacy_backup
                    .then_some(Remedy::RestoreAndConvertLegacy),
            ]
            .into_iter()
            .flatten()
        }

        #[test]
        fn non_regular_toml_requires_moving_it_aside_before_each_remedy() {
            let cases: Vec<_> = refusal_cases()
                .filter(|case| case.fault == "no_roots")
                .collect();
            assert_eq!(cases.len(), 8);
            for kind in NonRegular::ALL {
                for case in &cases {
                    for remedy in remedies(case) {
                        let files = Files::new(case.backup, case.legacy, case.legacy_backup);
                        kind.install(&files.live, &files.base);
                        follow_remedy(&files, &files.live, case, remedy);
                    }
                }
            }
        }

        #[test]
        fn unconverted_non_regular_legacy_requires_moving_it_aside() {
            let cases: Vec<_> = refusal_cases()
                .filter(|case| case.legacy && matches!(case.fault, "legacy" | "Missing"))
                .collect();
            assert_eq!(cases.len(), 4);
            for kind in NonRegular::ALL {
                for case in &cases {
                    for remedy in remedies(case) {
                        let files = Files::new(case.backup, false, case.legacy_backup);
                        kind.install(&files.legacy, &files.base);
                        follow_remedy(&files, &files.legacy, case, remedy);
                    }
                }
            }
        }

        #[test]
        fn damaged_toml_counts_non_regular_legacy_as_present() {
            let cases: Vec<_> = refusal_cases()
                .filter(|case| case.legacy && matches!(case.fault, "parse" | "no_roots"))
                .collect();
            assert_eq!(cases.len(), 8);
            for kind in NonRegular::ALL {
                for case in &cases {
                    let files = Files::new(case.backup, false, case.legacy_backup);
                    kind.install(&files.legacy, &files.base);
                    case.install_fault(&files.live);
                    files.assert_refused(&files.message(case.message));
                    files.assert_reset(true, case.backup);
                }
            }
        }

        #[test]
        fn valid_toml_warns_about_non_regular_legacy_with_each_backup_combination() {
            for kind in NonRegular::ALL {
                for (backup, legacy_backup) in
                    [(false, false), (false, true), (true, false), (true, true)]
                {
                    let files = Files::new(backup, false, legacy_backup);
                    kind.install(&files.legacy, &files.base);
                    files.write_toml(&files.live, "notes");
                    files.assert_loaded(Some("notes"), true, backup);
                }
            }
        }

        #[test]
        fn operator_and_managed_entries_retain_regular_file_follow_behavior_across_nio_entry_kinds()
        {
            let case = refusal_cases()
                .find(|case| case.name == "reset_x000" && case.fault == "no_roots")
                .unwrap();
            for kind in [NonRegular::Directory, NonRegular::DanglingLink] {
                let files = Files::new(false, false, false);
                kind.install(&files.live, &files.base);
                follow_remedy(&files, &files.live, &case, Remedy::Reset);
            }

            let files = Files::new(false, false, false);
            let target = files.data.join("managed-target.toml");
            files.write_toml(&target, "notes");
            symlink(target.file_name().unwrap(), &files.live).unwrap();
            files.assert_loaded(Some("notes"), false, false);
        }

        #[test]
        fn live_link_to_a_device_is_refused_before_reading() {
            let case = refusal_cases()
                .find(|case| case.name == "reset_x000" && case.fault == "no_roots")
                .unwrap();
            for remedy in remedies(&case) {
                let files = Files::new(false, false, false);
                symlink("/dev/null", &files.live).unwrap();
                follow_remedy(&files, &files.live, &case, remedy);
            }
        }

        #[test]
        fn backup_entries_count_only_when_they_resolve_to_regular_files() {
            for kind in NonRegular::ALL {
                let files = Files::new(false, false, false);
                kind.install(&files.backup, &files.base);
                kind.install(&files.legacy_backup, &files.base);
                files.assert_loaded(None, false, false);
            }
            let files = Files::new(false, false, false);
            let target = files.base.join("saved");
            files.write_toml(&target, "toml-backup");
            symlink(&target, &files.backup).unwrap();
            let case = refusal_cases().find(|case| case.name == "reset_d").unwrap();
            files.assert_refused(&files.message(case.message));
            files.assert_reset(false, true);

            let files = Files::new(false, false, false);
            let target = files.base.join("saved");
            fs::write(&target, files.legacy_text("legacy-saved")).unwrap();
            symlink(&target, &files.legacy_backup).unwrap();
            let case = refusal_cases().find(|case| case.name == "reset_b").unwrap();
            files.assert_refused(&files.message(case.message));
            files.assert_reset(false, false);
        }

        #[test]
        fn wrong_type_roots_is_reported_by_the_decoder() {
            let files = Files::new(false, false, false);
            fs::write(&files.live, b"roots = 42\n").unwrap();
            let input = load_managed_roots(&files.data).unwrap();
            let error = files.decode(input.tree).unwrap_err();
            assert_eq!(
                error.to_string(),
                files.message("{T}: 1: roots has type INTEGER rather than OBJECT")
            );
        }
    }

    #[test]
    fn malformed_secret_line_is_redacted() {
        let source = format!("auth.proxySecret = \"{SECRET}\" invalid\n");
        let error = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap_err();
        assert_redacted(&error);
        assert!(error.source().is_none());
        assert!(matches!(error, TomlParseError::Syntax { .. }));
    }

    #[test]
    fn tree_and_nested_values_redact_keys_and_values() {
        let source = format!("auth = {{ \"{SECRET}\" = [{{ proxySecret = \"{SECRET}\" }}] }}\n");
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let auth = tree.root().get("auth").unwrap();
        let TomlValue::Table(table) = auth.value() else {
            panic!("expected an inline table");
        };
        let array = table.get(SECRET).unwrap();
        let TomlValue::Array(entries) = array.value() else {
            panic!("expected an array");
        };
        let TomlValue::Table(entry) = entries[0].value() else {
            panic!("expected a table in the array");
        };
        let value = entry.get("proxySecret").unwrap().value();
        assert!(matches!(value, TomlValue::String(secret) if secret == SECRET));

        for formatted in [
            tree.to_string(),
            format!("{tree:#?}"),
            format!("{table:?}"),
            format!("{array:?}"),
            format!("{value:?}"),
        ] {
            assert!(
                !formatted.contains(SECRET),
                "tree formatting quoted the secret"
            );
        }
    }

    #[test]
    fn strings_and_keys_are_literal_and_directives_are_syntax_errors() {
        let source = r#"
name = "elsewhere"
include = "another.toml"
same_file = "${name}"
environment = '${?PLAINBASE_PROXY_SECRET}'
labels = { "docs.v1" = "Text" }
dotted.key = "Other"
"#;
        let path = Path::new("plainbase.toml");
        let tree = TomlTree::parse(path, source.as_bytes()).unwrap();
        let root = tree.root();
        for (key, expected) in [
            ("include", "another.toml"),
            ("same_file", "${name}"),
            ("environment", "${?PLAINBASE_PROXY_SECRET}"),
        ] {
            assert!(
                matches!(root.get(key).unwrap().value(), TomlValue::String(value) if value == expected)
            );
        }
        let TomlValue::Table(labels) = root.get("labels").unwrap().value() else {
            panic!("expected labels table");
        };
        assert!(labels.get("docs.v1").is_some());
        assert!(labels.get("docs").is_none());
        assert!(root.get("dotted.key").is_none());
        let TomlValue::Table(dotted) = root.get("dotted").unwrap().value() else {
            panic!("expected dotted table");
        };
        assert!(dotted.get("key").is_some());
        for invalid in [r#"include "another.toml""#, "name = ${key}"] {
            assert!(matches!(
                TomlTree::parse(path, invalid.as_bytes()),
                Err(TomlParseError::Syntax { .. })
            ));
        }
    }

    #[test]
    fn tables_keep_first_appearance_order_even_when_declared_explicitly_later() {
        let source = r#"[roots.zulu.folderLabels]
"z.v1" = "Z"
"a.v1" = "A"
[roots.alpha]
[roots.zulu]
path = "/zulu"
"#;
        let tree = TomlTree::parse(Path::new("roots.toml"), source.as_bytes()).unwrap();
        let TomlValue::Table(roots) = tree.root().get("roots").unwrap().value() else {
            panic!("expected roots table");
        };
        assert_eq!(
            roots.iter().map(|(key, _)| key).collect::<Vec<_>>(),
            ["zulu", "alpha"]
        );
        let zulu = roots.get("zulu").unwrap();
        assert_eq!(
            zulu.position(),
            TomlPosition {
                byte_offset: 0,
                line: 1,
                column: 1
            }
        );
        let TomlValue::Table(zulu) = zulu.value() else {
            panic!("expected root table");
        };
        let TomlValue::Table(labels) = zulu.get("folderLabels").unwrap().value() else {
            panic!("expected folder labels table");
        };
        assert_eq!(string_entries(labels), [("z.v1", "Z"), ("a.v1", "A")]);
    }

    #[test]
    fn every_declaration_spelling_keeps_first_appearance_order() {
        let source = r#"[b.x]
v = 1
[c]
[b]
w = 2
[[t]]
n = 1
[d]
z.second = "2"
z.first = "1"
i = { second = "2", first = "1" }
[[t]]
n = 2
"#;
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let root = tree.root();
        assert_eq!(keys(root), ["b", "c", "t", "d"]);
        assert_eq!(keys(child(root, "b")), ["x", "w"]);
        let d = child(root, "d");
        assert_eq!(keys(d), ["z", "i"]);
        for spelling in ["z", "i"] {
            assert_eq!(
                string_entries(child(d, spelling)),
                [("second", "2"), ("first", "1")]
            );
        }
        let TomlValue::Array(members) = root.get("t").unwrap().value() else {
            panic!("expected an array of tables");
        };
        let numbers: Vec<_> = members
            .iter()
            .map(|member| {
                let TomlValue::Table(member) = member.value() else {
                    panic!("expected an array member table");
                };
                let TomlValue::Integer { value } = member.get("n").unwrap().value() else {
                    panic!("expected an integer");
                };
                *value
            })
            .collect();
        assert_eq!(numbers, [1, 2]);
    }

    fn keys(table: &TomlTable) -> Vec<&str> {
        table.iter().map(|(key, _)| key).collect()
    }

    fn child<'a>(table: &'a TomlTable, key: &str) -> &'a TomlTable {
        let TomlValue::Table(child) = table.get(key).unwrap().value() else {
            panic!("expected a table at {key}");
        };
        child
    }

    fn string_entries(table: &TomlTable) -> Vec<(&str, &str)> {
        table
            .iter()
            .map(|(key, node)| {
                let TomlValue::String(value) = node.value() else {
                    panic!("expected a string at {key}");
                };
                (key, value.as_str())
            })
            .collect()
    }

    #[test]
    fn native_toml_types_and_array_order_are_preserved() {
        let source = r#"values = [0x2a, -1.25, false, 1979-05-27T07:32:00Z]
[[items]]
name = "first"
[[items]]
name = "second"
"#;
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let TomlValue::Array(values) = tree.root().get("values").unwrap().value() else {
            panic!("expected an array of values");
        };
        assert_eq!(values.len(), 4);
        assert!(matches!(
            values[0].value(),
            TomlValue::Integer { value: 42, .. }
        ));
        assert!(matches!(
            values[1].value(),
            TomlValue::Float { value: -1.25, .. }
        ));
        assert!(matches!(values[2].value(), TomlValue::Boolean(false)));
        assert!(matches!(values[3].value(), TomlValue::Datetime(_)));

        let TomlValue::Array(items) = tree.root().get("items").unwrap().value() else {
            panic!("expected an array of tables");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].position().line, 2);
        assert_eq!(items[1].position().line, 4);
        for (item, name) in items.iter().zip(["first", "second"]) {
            let TomlValue::Table(item) = item.value() else {
                panic!("expected an array member table");
            };
            assert!(
                matches!(item.get("name").unwrap().value(), TomlValue::String(value) if value == name)
            );
        }
    }

    #[test]
    fn preserves_origin_and_positions_across_crlf_and_unicode() {
        let path = Path::new("/data/plainbase.toml");
        let source = "# provenance\r\n\"é🙂\" = \"literal\"\r\n";
        let tree = TomlTree::parse(path, source.as_bytes()).unwrap();
        assert_eq!(tree.origin(), path);
        assert_eq!(
            tree.root().get("é🙂").unwrap().position(),
            TomlPosition {
                byte_offset: 25,
                line: 2,
                column: 8
            },
        );
        let invalid = "# provenance\r\n\"é🙂\" = !";
        let error = TomlTree::parse(path, invalid.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 25, line: 2, column: 8 } }
                if origin == path
        ));
        assert_eq!(error.to_string(), "/data/plainbase.toml:2:8: invalid TOML");
    }

    #[test]
    fn overlong_dotted_keys_report_the_offending_segment() {
        let path = Path::new("plainbase.toml");
        let key = "part.".repeat(80);
        // Each prefix ends its last key with a different terminator, so the count must restart
        // after `=`, after `]` and after `]]`.
        for prefix in [
            "# heading\n\n[a.b]\nc.d = 1\n",
            "# heading\n\nc.d = 1\n[a.b]\n",
            "# heading\n\nc.d = 1\n[[a.b]]\n",
        ] {
            for (before, after) in [
                ("", " = 1"),
                ("table = { ", " = 1 }"),
                ("[[", "]]"),
                ("[", "]"),
            ] {
                let source = format!("{prefix}{before}{key}extra{after}");
                let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
                let expected = TomlPosition {
                    byte_offset: prefix.len() + before.len() + key.len(),
                    line: 5,
                    column: before.len() + key.len() + 1,
                };
                let TomlParseError::Syntax { position, .. } = error else {
                    panic!("expected a syntax error");
                };
                assert_eq!(position, expected, "{prefix:?} then {before:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_origin_uses_jvm_replacement_boundaries() {
        use std::os::unix::ffi::OsStrExt;

        let path = Path::new(std::ffi::OsStr::from_bytes(b"\xed\xa0\x80/plainbase.toml"));
        let tree = TomlTree::parse(path, b"").unwrap();
        assert_eq!(
            tree.to_string(),
            "TOML configuration from \u{fffd}/plainbase.toml"
        );
        let error = TomlTree::parse(path, b"a = !").unwrap_err();
        assert_eq!(
            error.to_string(),
            "\u{fffd}/plainbase.toml:1:5: invalid TOML"
        );
        let error = TomlTree::parse(path, b"\xff").unwrap_err();
        assert_eq!(
            error.to_string(),
            "\u{fffd}/plainbase.toml:1:1: invalid UTF-8 at byte 0"
        );
    }

    #[test]
    fn spawn_error_leaves_the_os_error_to_the_source_chain() {
        let error = TomlParseError::Spawn {
            path: PathBuf::from("plainbase.toml"),
            source: io::Error::other("thread unavailable"),
        };
        assert_eq!(
            error.to_string(),
            "plainbase.toml: could not start TOML parser thread"
        );
        assert_eq!(error.source().unwrap().to_string(), "thread unavailable");
    }

    #[test]
    fn leading_bom_does_not_count_toward_the_error_column() {
        let source = "\u{feff}a = !";
        let error = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap_err();
        let TomlParseError::Syntax { position, .. } = error else {
            panic!("expected a syntax error");
        };
        assert_eq!(
            position,
            TomlPosition {
                byte_offset: 7,
                line: 1,
                column: 5
            }
        );
    }

    #[test]
    fn large_inline_array_keeps_the_last_unicode_column() {
        let source = format!(r#"values = ["é🙂", {}9]"#, "0, ".repeat(99_998));
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let TomlValue::Array(values) = tree.root().get("values").unwrap().value() else {
            panic!("expected an array of values");
        };
        assert_eq!(values.len(), 100_000);
        assert_eq!(
            values.last().unwrap().position(),
            TomlPosition {
                byte_offset: 300_014,
                line: 1,
                column: 300_011,
            },
        );
    }

    #[test]
    fn invalid_utf8_keeps_the_original_byte_offset_and_redacts_input() {
        let path = Path::new("roots.toml");
        let prefix = format!("# {SECRET}\r\n#é🙂");
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.push(0xff);
        let error = TomlTree::parse(path, &bytes).unwrap_err();
        let offset = prefix.len();
        assert!(matches!(
            &error,
            TomlParseError::InvalidUtf8 { path: origin, position: TomlPosition { byte_offset, line: 2, column: 4 } }
                if origin == path && *byte_offset == offset
        ));
        assert_eq!(
            error.to_string(),
            format!("roots.toml:2:4: invalid UTF-8 at byte {offset}")
        );
        // A byte buffer would print as decimal numbers, which a search for the sentinel text cannot see.
        assert_eq!(
            format!("{error:?}"),
            format!(
                "InvalidUtf8 {{ path: \"roots.toml\", position: TomlPosition {{ byte_offset: {offset}, line: 2, column: 4 }} }}"
            )
        );
        assert_redacted(&error);
        assert!(error.source().is_none());
    }

    #[test]
    fn empty_document_has_no_entries() {
        let tree = TomlTree::parse(Path::new("roots.toml"), b"").unwrap();
        assert_eq!(tree.root().iter().len(), 0);
    }

    #[test]
    fn malformed_inline_table_before_deep_arrays_returns_syntax() {
        assert_malformed_nesting_returns_first_error(10_000);
    }

    #[test]
    fn malformed_inline_table_before_very_deep_arrays_returns_syntax() {
        assert_malformed_nesting_returns_first_error(1_000_000);
    }

    fn assert_malformed_nesting_returns_first_error(repetitions: usize) {
        let path = Path::new("plainbase.toml");
        let source = format!(
            "a = {{{}}}\nb = {}",
            "{}".repeat(repetitions),
            "[".repeat(repetitions)
        );
        let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 5, line: 1, column: 6 } }
                if origin == path
        ));
        assert_eq!(error.to_string(), "plainbase.toml:1:6: invalid TOML");
        assert!(error.source().is_none());
    }

    #[test]
    fn malformed_inline_table_before_very_deep_inline_tables_returns_syntax() {
        let path = Path::new("plainbase.toml");
        let source = format!(
            "a = {{{}}}\nb = {}",
            "{}".repeat(1_000_000),
            "{ v = ".repeat(1_000_000)
        );
        let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 5, line: 1, column: 6 } }
                if origin == path
        ));
        assert_eq!(error.to_string(), "plainbase.toml:1:6: invalid TOML");
        assert!(error.source().is_none());
    }

    #[test]
    fn very_deep_arrays_report_the_first_open_past_the_limit() {
        let path = Path::new("plainbase.toml");
        let source = format!("a = {}", "[".repeat(1_000_000));
        let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 84, line: 1, column: 85 } }
                if origin == path
        ));
    }

    #[test]
    fn value_nesting_matches_the_parser_limit() {
        let path = Path::new("plainbase.toml");
        for (open, close) in [("[", "]"), ("{ value = ", "}")] {
            let nested = |depth| format!("a = {}0{}", open.repeat(depth), close.repeat(depth));
            assert!(TomlTree::parse(path, nested(80).as_bytes()).is_ok());

            let error = TomlTree::parse(path, nested(81).as_bytes()).unwrap_err();
            let offset = 4 + 80 * open.len();
            assert!(matches!(
                &error,
                TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset, line: 1, column } }
                    if origin == path && *byte_offset == offset && *column == offset + 1
            ));
        }
    }

    #[test]
    fn deep_toml_parses_or_returns_redacted_syntax_on_a_small_stack() {
        thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let path = Path::new("plainbase.toml");
                // A header and a key of `segments` segments, then `layers` inline tables keyed the same way.
                let document = |layers: usize, segments: usize| {
                    let dotted = format!("{}leaf", "node.".repeat(segments - 1));
                    let layer = format!("{{ {dotted} = ");
                    let source = format!(
                        "[{dotted}]\n{dotted} = {}\"{SECRET}\"{}",
                        layer.repeat(layers),
                        "}".repeat(layers)
                    );
                    (dotted, source)
                };
                // The most `Document::parse` accepts: 80 nested values, each key 80 segments long.
                let depth = 80;
                let (dotted, source) = document(depth, 80);
                let tree = TomlTree::parse(path, source.as_bytes()).unwrap();
                let mut table = tree.root();
                let mut keys = std::iter::repeat_n(dotted.as_str(), depth + 2)
                    .flat_map(|path| path.split('.'))
                    .peekable();
                while let Some(key) = keys.next() {
                    let node = table.get(key).unwrap();
                    if keys.peek().is_none() {
                        assert!(matches!(node.value(), TomlValue::String(value) if value == SECRET));
                    } else {
                        let TomlValue::Table(child) = node.value() else {
                            panic!("expected a dotted table");
                        };
                        table = child;
                    }
                }
                drop(tree);

                for (case, invalid) in [
                    ("one nested value past the limit", document(depth + 1, 80).1),
                    ("one key segment past the limit", document(depth, 81).1),
                    ("late unterminated string", format!("{source}\nlate = \"{SECRET}")),
                    ("trailing junk", format!("{source} invalid")),
                    ("unclosed inline table", source.strip_suffix('}').unwrap().to_owned()),
                ] {
                    let error = TomlTree::parse(path, invalid.as_bytes()).expect_err(case);
                    assert_redacted(&error);
                    assert!(
                        matches!(&error, TomlParseError::Syntax { path: origin, .. } if origin == path),
                        "expected a syntax error for {case}"
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn assert_redacted(error: &(dyn Error + 'static)) {
        let mut cause = Some(error);
        while let Some(error) = cause {
            assert!(
                !error.to_string().contains(SECRET),
                "Display quoted the secret"
            );
            assert!(
                !format!("{error:?}").contains(SECRET),
                "Debug quoted the secret"
            );
            cause = error.source();
        }
    }
}
