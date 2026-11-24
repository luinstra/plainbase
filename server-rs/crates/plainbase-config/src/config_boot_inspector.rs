//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ConfigBootInspector.kt`.

use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};

use indexmap::IndexSet;
use plainbase_domain::discussion::is_reserved_top_segment;
use plainbase_domain::root::{BootRefusal, Kind, RootName};
use plainbase_domain::theming::THEMES_DIRECTORY;
use rustix::fs::{Access, access};

use crate::config_loader::regular_backup;
use crate::{
    ConfigValuePolicy, MISSING_S3_CREDENTIALS_MESSAGE, ManagedRootsFile, ManagedRootsLoadError,
    PlainbaseConfig, RootsOrigin, StorageBackend, TransportSecurityPolicy, invocation_path,
};

/// Stateless configuration and filesystem inspection shared by serving and topology commands.
#[derive(Debug)]
pub struct ConfigBootInspector;

/// Invalid topology aborts startup or is logged by an offline command as an unsuccessful run.
#[derive(Debug, thiserror::Error)]
pub enum ConfigBootInspectionError {
    #[error("{0}")]
    Refused(String),
    #[error("Required value was null.")]
    MissingLocalPath,
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The installed managed roots backup cannot be inspected.
    #[error(transparent)]
    ManagedRoots(#[from] ManagedRootsLoadError),
}

impl ConfigBootInspector {
    /// Returns the declared serving root, or the first topology refusal for legacy callers.
    pub fn require_content_dir(
        config: &PlainbaseConfig,
    ) -> Result<&Path, ConfigBootInspectionError> {
        if let Some(refusal) = Self::topology_refusals(config)?.into_iter().next() {
            return Err(ConfigBootInspectionError::Refused(refusal.message));
        }
        if config.storage.backend == StorageBackend::Object {
            return Ok(&config.content_dir);
        }
        if config.roots.origin == RootsOrigin::Explicit {
            return config
                .roots
                .primary()
                .local_path()
                .ok_or(ConfigBootInspectionError::MissingLocalPath);
        }
        Ok(&config.content_dir)
    }

    /// Collects independent faults before consumers partition them. A first fault must not hide a
    /// candidate fault from the topology command's comparison against its baseline.
    pub fn boot_refusals(
        config: &PlainbaseConfig,
    ) -> Result<Vec<BootRefusal>, ConfigBootInspectionError> {
        let mut refusals = Self::topology_refusals(config)?;
        if let Some(message) = TransportSecurityPolicy::derive(config).bind_refusal {
            refusals.push(BootRefusal {
                kind: Kind::BindGuard,
                roots: IndexSet::new(),
                message,
            });
        }
        Ok(refusals)
    }

    /// Emits filesystem observations in their established order; pure warning text stays with its owner.
    pub fn roots_warnings(
        config: &PlainbaseConfig,
    ) -> Result<Vec<String>, ConfigBootInspectionError> {
        let mut warnings = Self::data_dir_containment_warnings(config)?;
        if let Some(warning) = Self::managed_roots_backup_warning(config)? {
            warnings.push(warning);
        }
        if config.roots.origin != RootsOrigin::Explicit {
            return Ok(warnings);
        }
        if let Some(warning) = ConfigValuePolicy::ignored_content_dir_warning(config) {
            warnings.push(warning);
        }
        for extra in config.roots.extras() {
            let declared = extra
                .local_path()
                .ok_or(ConfigBootInspectionError::MissingLocalPath)?;
            if Self::canonical_root_path_or_null(declared).is_none() {
                warnings.push(format!(
                    "roots.{}.path does not exist or is not a readable/searchable directory: {} \
                     - the root will serve 503 for every request until the path is restored AND the server is \
                     restarted (its pages, aliases and checkpoints are left untouched in the meantime)",
                    extra.name.value(), path_text(declared)
                ));
            }
        }
        warnings.extend(ConfigValuePolicy::editable_glob_warnings(config));
        Ok(warnings)
    }

    // Legacy and explicit messages name different paths, but shared predicates and structured keys
    // keep the faults aligned across a topology change.
    fn topology_refusals(
        config: &PlainbaseConfig,
    ) -> Result<Vec<BootRefusal>, ConfigBootInspectionError> {
        if config.storage.backend == StorageBackend::Object {
            Ok(Self::object_key_refusals(config))
        } else if config.roots.origin == RootsOrigin::Explicit {
            Self::explicit_root_refusals(config)
        } else {
            Self::legacy_refusals(config)
        }
    }

    fn object_key_refusals(config: &PlainbaseConfig) -> Vec<BootRefusal> {
        let mut refusals = Vec::new();
        let mut refuse = |message: &str| {
            refusals.push(BootRefusal {
                kind: Kind::ObjectKeys,
                roots: IndexSet::new(),
                message: message.to_owned(),
            })
        };
        if config.roots.origin == RootsOrigin::Explicit {
            refuse(
                "[roots] cannot be combined with storage.backend=object in this release (ADR-0011 D10)",
            );
        }
        if config.storage.endpoint.is_none() {
            refuse(
                "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)",
            );
        }
        if config.storage.bucket.is_none() {
            refuse("storage.object.bucket is required when storage.backend=object");
        }
        if config.storage.access_key_id.is_none() || config.storage.secret_access_key.is_none() {
            refuse(MISSING_S3_CREDENTIALS_MESSAGE);
        }
        refusals
    }

    fn legacy_refusals(
        config: &PlainbaseConfig,
    ) -> Result<Vec<BootRefusal>, ConfigBootInspectionError> {
        let mut refusals = Vec::new();
        let content = path_text(&config.content_dir);
        if let Some(fault) = Self::primary_fault(&config.content_dir) {
            let message = match fault {
                PrimaryFault::NotADirectory => {
                    format!("CONTENT_DIR does not exist or is not a directory: {content}")
                }
                PrimaryFault::NotTraversable => format!(
                    "CONTENT_DIR is not readable/searchable: {content} (fix its permissions so the server can serve it)"
                ),
            };
            refusals.push(BootRefusal {
                kind: Kind::PrimaryUnusable,
                roots: IndexSet::from([RootName::PRIMARY]),
                message,
            });
        }
        let declared = Self::absolute_normalized(&config.content_dir)?;
        let comparable = Self::comparable_root_path(&declared)?;
        if let Some(fault) = Self::data_dir_fault(config, &declared, &comparable)? {
            let data = Self::data_dir_declared(config)?;
            let data = path_text(&data);
            let message = match fault {
                DataDirFault::SameDirectory => format!(
                    "DATA_DIR and CONTENT_DIR must be different directories (both are {content}): \
                     app-owned state (plainbase.db, search.db) inside the user-owned content root would \
                     re-trigger the watcher after every rebuild - a self-sustaining rebuild loop (§4 separation)"
                ),
                DataDirFault::ThemesDirectory => format!(
                    "CONTENT_DIR is DATA_DIR/{THEMES_DIRECTORY} ({}): theme files there are served before login, \
                     so it cannot be a content root",
                    path_text(&comparable)
                ),
                DataDirFault::ReservedCollection => format!(
                    "DATA_DIR ({data}) is inside CONTENT_DIR's reserved .plainbase directory, \
                     which holds Discussions: place DATA_DIR outside .plainbase"
                ),
                DataDirFault::AliasedNesting => format!(
                    "DATA_DIR ({data}) is inside CONTENT_DIR on disk but not by its declared path \
                     ({}): declare CONTENT_DIR and DATA_DIR through consistent paths so the app-state exclusion can apply",
                    path_text(&declared)
                ),
            };
            refusals.push(BootRefusal {
                kind: Kind::RootVsDataDir,
                roots: IndexSet::from([RootName::PRIMARY]),
                message,
            });
        }
        Ok(refusals)
    }

    // Order controls the first-only error and command diagnostics. A failed primary canonicalization
    // must still allow independent faults to be collected for the candidate/baseline comparison.
    fn explicit_root_refusals(
        config: &PlainbaseConfig,
    ) -> Result<Vec<BootRefusal>, ConfigBootInspectionError> {
        let mut refusals = Vec::new();
        let primary = config
            .roots
            .primary()
            .local_path()
            .ok_or(ConfigBootInspectionError::MissingLocalPath)?;
        let fault = Self::primary_fault(primary);
        if let Some(fault) = fault {
            let message = match fault {
                PrimaryFault::NotADirectory => format!(
                    "roots.docs.path does not exist or is not a directory: {}",
                    path_text(primary)
                ),
                PrimaryFault::NotTraversable => format!(
                    "roots.docs.path is not readable/searchable: {} (fix its permissions so the server can serve it)",
                    path_text(primary)
                ),
            };
            refusals.push(BootRefusal {
                kind: Kind::PrimaryUnusable,
                roots: IndexSet::from([RootName::PRIMARY]),
                message,
            });
        }
        let mut canonical = Vec::with_capacity(config.roots.list().len());
        for root in config.roots.list() {
            let declared = root
                .local_path()
                .ok_or(ConfigBootInspectionError::MissingLocalPath)?;
            let comparable = if root.name == RootName::PRIMARY {
                match declared.canonicalize() {
                    Ok(path) => path,
                    Err(error) => {
                        if fault.is_none() {
                            refusals.push(BootRefusal {
                                kind: Kind::PrimaryUnusable,
                                roots: IndexSet::from([RootName::PRIMARY]),
                                message: format!(
                                    "roots.docs.path cannot be resolved: {} ({})",
                                    path_text(declared),
                                    canonicalization_message(declared, &error)
                                ),
                            });
                        }
                        Self::best_effort_canonical(declared)?
                    }
                }
            } else {
                Self::comparable_root_path(declared)?
            };
            canonical.push((&root.name, declared, comparable));
        }
        // Walk declaration order, including names within each pair, because diagnostic order is observable.
        for (i, (a_name, _, a_path)) in canonical.iter().enumerate() {
            for (b_name, _, b_path) in &canonical[i + 1..] {
                let message = if a_path == b_path {
                    Some(format!(
                        "roots.{a_name} and roots.{b_name} resolve to the same directory: {}",
                        path_text(a_path)
                    ))
                } else if a_path.starts_with(b_path) {
                    Some(format!(
                        "roots.{a_name} ({}) is nested inside roots.{b_name} ({}): roots must be disjoint directories",
                        path_text(a_path),
                        path_text(b_path)
                    ))
                } else if b_path.starts_with(a_path) {
                    Some(format!(
                        "roots.{b_name} ({}) is nested inside roots.{a_name} ({}): roots must be disjoint directories",
                        path_text(b_path),
                        path_text(a_path)
                    ))
                } else {
                    None
                };
                if let Some(message) = message {
                    refusals.push(BootRefusal {
                        kind: Kind::RootPair,
                        roots: IndexSet::from([(*a_name).clone(), (*b_name).clone()]),
                        message,
                    });
                }
            }
        }
        for (name, declared, comparable) in canonical {
            if let Some(fault) = Self::data_dir_fault(config, declared, &comparable)? {
                let data = Self::data_dir_declared(config)?;
                let data = path_text(&data);
                let message = match fault {
                    DataDirFault::SameDirectory => format!(
                        "roots.{name} and DATA_DIR must be different directories (both are {}): \
                         app-owned state (plainbase.db, search.db) inside a docs root would re-trigger the \
                         watcher after every rebuild (§4 separation)",
                        path_text(&comparable)
                    ),
                    DataDirFault::ThemesDirectory => format!(
                        "roots.{name} is DATA_DIR/{THEMES_DIRECTORY} ({}): theme files there are served before login, \
                         so it cannot be a content root",
                        path_text(&comparable)
                    ),
                    DataDirFault::ReservedCollection => format!(
                        "DATA_DIR ({data}) is inside roots.{name}'s reserved .plainbase directory, \
                         which holds Discussions: place DATA_DIR outside .plainbase"
                    ),
                    DataDirFault::AliasedNesting => format!(
                        "DATA_DIR ({data}) is inside roots.{name} on disk but not by its declared path \
                         ({}): declare the root and DATA_DIR through consistent paths so the app-state exclusion can apply",
                        path_text(declared)
                    ),
                };
                refusals.push(BootRefusal {
                    kind: Kind::RootVsDataDir,
                    roots: IndexSet::from([name.clone()]),
                    message,
                });
            }
        }
        Ok(refusals)
    }

    #[must_use]
    fn primary_fault(path: &Path) -> Option<PrimaryFault> {
        if !path.is_dir() {
            Some(PrimaryFault::NotADirectory)
        } else if access(path, Access::READ_OK | Access::EXEC_OK).is_err() {
            // Check actual process access, including ACLs and searchable directories, not just mode bits.
            Some(PrimaryFault::NotTraversable)
        } else {
            None
        }
    }

    // Equality and hidden DATA_DIR-inside-root nesting are fatal. The reverse is warning-only,
    // except DATA_DIR/themes, whose files are served before login.
    fn data_dir_fault(
        config: &PlainbaseConfig,
        declared: &Path,
        comparable: &Path,
    ) -> io::Result<Option<DataDirFault>> {
        let data = Self::data_dir_comparable(config)?;
        let reserved = data
            .strip_prefix(comparable)
            .ok()
            .and_then(|relative| relative.components().next())
            .and_then(|segment| segment.as_os_str().to_str())
            .is_some_and(is_reserved_top_segment);
        Ok(if comparable == data {
            Some(DataDirFault::SameDirectory)
        } else if Self::is_themes_directory(comparable, &data) {
            Some(DataDirFault::ThemesDirectory)
        } else if reserved {
            Some(DataDirFault::ReservedCollection)
        } else if data.starts_with(comparable)
            && !declared_starts_with(&Self::data_dir_declared(config)?, declared)
        {
            // The store excludes app state lexically, so an alias must not hide app state inside content.
            Some(DataDirFault::AliasedNesting)
        } else {
            None
        })
    }

    #[must_use]
    fn is_themes_directory(path: &Path, data_dir: &Path) -> bool {
        // Against ASCII "themes", JVM case-insensitive equality also admits long s. No supplementary
        // character can match, so char comparison here agrees with the JVM's UTF-16 comparison.
        path.parent() == Some(data_dir)
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.chars().count() == THEMES_DIRECTORY.len()
                        && name
                            .chars()
                            .zip(THEMES_DIRECTORY.chars())
                            .all(|(c, target)| {
                                c.eq_ignore_ascii_case(&target)
                                    || (c == '\u{017f}' && target == 's')
                            })
                })
    }

    fn data_dir_comparable(config: &PlainbaseConfig) -> io::Result<PathBuf> {
        match config.data_dir.canonicalize() {
            Ok(path) => Ok(path),
            Err(_) => Self::best_effort_canonical(&config.data_dir),
        }
    }

    fn data_dir_declared(config: &PlainbaseConfig) -> io::Result<PathBuf> {
        Self::absolute_normalized(&config.data_dir)
    }

    fn comparable_root_path(declared: &Path) -> io::Result<PathBuf> {
        match Self::canonical_root_path_or_null(declared) {
            Some(path) => Ok(path),
            None => Self::best_effort_canonical(declared),
        }
    }

    #[must_use]
    fn canonical_root_path_or_null(path: &Path) -> Option<PathBuf> {
        if Self::primary_fault(path).is_some() {
            return None;
        }
        path.canonicalize().ok()
    }

    // Resolve the deepest existing ancestor so missing paths still participate in canonical comparisons.
    fn best_effort_canonical(path: &Path) -> io::Result<PathBuf> {
        let normalized = Self::absolute_normalized(path)?;
        let mut existing = normalized.as_path();
        while let Some(parent) = existing.parent() {
            if existing.exists() {
                break;
            }
            existing = parent;
        }
        Ok(match existing.canonicalize() {
            Ok(real) => {
                let remainder = normalized
                    .strip_prefix(existing)
                    .map_err(io::Error::other)?;
                // Resolving an empty relative path keeps the ancestor unchanged on the JVM.
                if remainder.as_os_str().is_empty() {
                    real
                } else {
                    real.join(remainder)
                }
            }
            Err(_) => normalized,
        })
    }

    fn absolute_normalized(path: &Path) -> io::Result<PathBuf> {
        let cwd = if path.is_absolute() {
            PathBuf::new()
        } else {
            std::env::current_dir()?
        };
        Ok(invocation_path(path, &cwd))
    }

    // A root inside DATA_DIR remains warning-only for single-volume installs, but a state wipe may
    // delete its content. The theme directory is excluded because serving it as content is fatal.
    fn data_dir_containment_warnings(config: &PlainbaseConfig) -> io::Result<Vec<String>> {
        let mut warnings = Vec::new();
        if config.storage.backend == StorageBackend::Object {
            return Ok(warnings);
        }
        let data = Self::data_dir_comparable(config)?;
        for root in config.roots.list() {
            let Some(declared) = root.local_path() else {
                continue;
            };
            let comparable = Self::comparable_root_path(declared)?;
            if Self::is_themes_directory(&comparable, &data) {
                continue;
            }
            if comparable != data && comparable.starts_with(&data) {
                warnings.push(format!(
                    "roots.{} ({}) is INSIDE DATA_DIR ({}). This serves correctly, \
                     but DATA_DIR is app-owned state whose contents are routinely wiped and rebuilt (`search.db` and the \
                     object mirror are explicitly disposable) - a wipe here takes this root's content with it. Move the \
                     root outside DATA_DIR.", root.name.value(), path_text(&comparable), path_text(&data)
                ));
            }
        }
        Ok(warnings)
    }

    fn managed_roots_backup_warning(
        config: &PlainbaseConfig,
    ) -> Result<Option<String>, ConfigBootInspectionError> {
        let managed = config.managed_roots_path();
        let backup = ManagedRootsFile::backup_path(&managed)?;
        // A link to a regular backup counts. A directory or a broken link (missing target, a loop, or a path
        // through a regular file) is no backup, and a backup that cannot be inspected refuses.
        Ok(regular_backup(&backup)?.map(|backup| format!(
            "{} is left over from an interrupted `plainbase root` promote. {} itself is intact and is \
             the topology being served; remove the backup once you have satisfied yourself that is the topology you want.",
            path_text(backup), path_text(&managed)
        )))
    }
}

#[derive(Debug, Clone, Copy)]
enum PrimaryFault {
    NotADirectory,
    NotTraversable,
}

#[derive(Debug, Clone, Copy)]
enum DataDirFault {
    SameDirectory,
    ThemesDirectory,
    ReservedCollection,
    AliasedNesting,
}

pub(crate) fn path_text(path: &Path) -> Cow<'_, str> {
    // A filesystem name may contain invalid UTF-8. The JVM replaces an encoded surrogate as one
    // malformed sequence, while Rust's lossy path display emits three replacement characters.
    match path.to_str() {
        Some(text) => Cow::Borrowed(text),
        None => Cow::Owned(plainbase_domain::kt::decode_to_string(
            path.as_os_str().as_encoded_bytes(),
        )),
    }
}

#[must_use]
fn declared_starts_with(path: &Path, prefix: &Path) -> bool {
    // Java keeps dot components in directly constructed paths. Ignoring one here could hide app
    // state from the store's lexical exclusion, even though loaded configurations normalize paths.
    let mut components = path
        .as_os_str()
        .as_encoded_bytes()
        .split(|byte| *byte == b'/')
        .filter(|component| !component.is_empty());
    path.has_root() == prefix.has_root()
        && prefix
            .as_os_str()
            .as_encoded_bytes()
            .split(|byte| *byte == b'/')
            .filter(|component| !component.is_empty())
            .all(|component| components.next() == Some(component))
}

fn canonicalization_message(path: &Path, error: &io::Error) -> String {
    // Preserve the operator-facing filesystem exception text, including the JVM's special loop reason.
    if error.kind() == io::ErrorKind::NotFound
        || error.raw_os_error() == Some(rustix::io::Errno::ACCESS.raw_os_error())
    {
        return path_text(path).into_owned();
    }
    if error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) {
        return format!(
            "{}: Too many levels of symbolic links or unable to access attributes of symbolic link",
            path_text(path)
        );
    }
    let reason = error.to_string();
    let suffix = error
        .raw_os_error()
        .map(|code| format!(" (os error {code})"));
    let reason = suffix
        .as_deref()
        .and_then(|suffix| reason.strip_suffix(suffix))
        .unwrap_or(&reason);
    format!("{}: {reason}", path_text(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConfigSource, RootsConfig};
    use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootRegistry};
    use std::fs;
    use std::sync::Arc;

    const MESSAGES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/boot-inspector/messages.tsv"
    ));
    const CASES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/boot-inspector/cases.tsv"
    ));

    fn base() -> tempfile::TempDir {
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap()
    }

    fn mkdir(path: &Path) -> PathBuf {
        fs::create_dir_all(path).unwrap();
        path.canonicalize().unwrap()
    }

    fn legacy(data: &Path, content: &Path) -> PlainbaseConfig {
        PlainbaseConfig::new(
            content.to_owned(),
            data.to_owned(),
            "127.0.0.1".to_owned(),
            PlainbaseConfig::DEFAULT_PORT,
        )
    }

    fn explicit(
        data: &Path,
        content: &Path,
        roots: impl IntoIterator<Item = (&'static str, PathBuf)>,
    ) -> PlainbaseConfig {
        let mut config = legacy(data, content);
        config.roots = Arc::new(
            RootsConfig::of(
                roots
                    .into_iter()
                    .map(|(name, path)| {
                        Root::new(
                            RootName::require(name).unwrap(),
                            RootBackend::Local { path },
                            name == "docs",
                            if name == "docs" {
                                HistoryMode::Auto
                            } else {
                                HistoryMode::Off
                            },
                        )
                    })
                    .collect(),
                RootsOrigin::Explicit,
                false,
                IndexSet::new(),
            )
            .unwrap(),
        );
        config
    }

    fn message(key: &str, name: &str, path: &Path, data: &Path) -> String {
        assert_eq!(MESSAGES.lines().count(), 15);
        MESSAGES
            .lines()
            .find_map(|line| {
                let (label, text) = line.split_once('\t').unwrap();
                (label == key).then_some(text)
            })
            .unwrap()
            .replace("@name@", name)
            .replace("@path@", path.to_str().unwrap())
            .replace("@data@", data.to_str().unwrap())
    }

    fn cases(kind: &str) -> impl Iterator<Item = &str> {
        assert_eq!(CASES.lines().count(), 8);
        CASES.lines().filter_map(move |line| {
            let (label, value) = line.split_once('\t').unwrap();
            (label == kind).then_some(value)
        })
    }

    fn single(config: &PlainbaseConfig, kind: Kind, names: &str, text: &str) {
        let refusals = ConfigBootInspector::boot_refusals(config).unwrap();
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].kind, kind);
        assert_eq!(
            refusals[0]
                .roots
                .iter()
                .map(RootName::value)
                .collect::<Vec<_>>()
                .join(","),
            names
        );
        assert_eq!(refusals[0].message, text);
        assert_eq!(
            ConfigBootInspector::require_content_dir(config)
                .unwrap_err()
                .to_string(),
            text
        );
    }

    fn clean(config: &PlainbaseConfig, expected: &Path) {
        assert!(
            ConfigBootInspector::boot_refusals(config)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            ConfigBootInspector::require_content_dir(config).unwrap(),
            expected
        );
    }

    #[test]
    fn synthesized_a_missing_content_dir_keeps_todays_exact_message() {
        let temp = base();
        let missing = temp.path().join("missing");
        let data = temp.path().join("data");
        single(
            &legacy(&data, &missing),
            Kind::PrimaryUnusable,
            "docs",
            &message("missing-legacy", "docs", &missing, &data),
        );
    }

    #[test]
    fn synthesized_data_dir_content_dir_keeps_todays_exact_message() {
        let temp = base();
        let path = temp.path().canonicalize().unwrap();
        single(
            &legacy(&path, &path),
            Kind::RootVsDataDir,
            "docs",
            &message("same-legacy", "docs", &path, &path),
        );
    }

    #[test]
    fn synthesized_strict_nesting_either_way_stays_legal_exactly_as_today() {
        let temp = base();
        let content = mkdir(&temp.path().join("content"));
        let data = mkdir(&content.join("data"));
        clean(&legacy(&data, &content), &content);
        let data = mkdir(&temp.path().join("outer"));
        let content = mkdir(&data.join("content"));
        clean(&legacy(&data, &content), &content);
    }

    #[test]
    fn a_data_dir_inside_the_reserved_directory_is_refused_for_legacy_and_explicit_roots() {
        let temp = base();
        let content = mkdir(&temp.path().join("content"));
        let data = mkdir(&content.join(".plainbase/state"));
        single(
            &legacy(&data, &content),
            Kind::RootVsDataDir,
            "docs",
            &message("reserved-legacy", "docs", &content, &data),
        );
        single(
            &explicit(&data, &content, [("docs", content.clone())]),
            Kind::RootVsDataDir,
            "docs",
            &message("reserved-explicit", "docs", &content, &data),
        );
    }

    #[test]
    fn explicit_data_dir_directory_cannot_be_a_content_root() {
        for directory in cases("theme") {
            let temp = base();
            let main = mkdir(&temp.path().join("docs"));
            let data = mkdir(&temp.path().join("data"));
            let themes = mkdir(&data.join(directory));
            single(
                &explicit(
                    &data,
                    &temp.path().join("legacy"),
                    [("docs", main.clone()), ("extra", themes.clone())],
                ),
                Kind::RootVsDataDir,
                "extra",
                &message("themes-explicit", "extra", &themes, &data),
            );
        }
    }

    #[test]
    fn legacy_content_dir_at_data_dir_directory_is_refused() {
        for directory in cases("theme") {
            let temp = base();
            let data = mkdir(&temp.path().join("data"));
            let themes = mkdir(&data.join(directory));
            single(
                &legacy(&data, &themes),
                Kind::RootVsDataDir,
                "docs",
                &message("themes-legacy", "docs", &themes, &data),
            );
        }
    }

    #[test]
    fn explicit_a_content_root_at_data_dir_relative_stays_warning_only() {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let data = mkdir(&temp.path().join("data"));
        for relative in cases("nested") {
            let inside = mkdir(&data.join(relative));
            let config = explicit(
                &data,
                &temp.path().join("legacy"),
                [("docs", main.clone()), ("extra", inside.clone())],
            );
            clean(&config, &main);
            assert_eq!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .join("\n"),
                message("containment", "extra", &inside, &data)
            );
        }
    }

    #[test]
    fn legacy_content_dir_at_data_dir_relative_stays_warning_only() {
        let temp = base();
        let data = mkdir(&temp.path().join("data"));
        for relative in cases("nested") {
            let inside = mkdir(&data.join(relative));
            let config = legacy(&data, &inside);
            clean(&config, &inside);
            assert_eq!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .join("\n"),
                message("containment", "docs", &inside, &data)
            );
        }
    }

    #[test]
    fn a_data_dir_elsewhere_under_a_root_keeps_todays_disposition() {
        let temp = base();
        let content = mkdir(&temp.path().join("content"));
        let data = mkdir(&content.join("state"));
        clean(&legacy(&data, &content), &content);
        clean(
            &explicit(&data, &content, [("docs", content.clone())]),
            &content,
        );
    }

    #[test]
    fn synthesized_wiring_seam_the_registrys_primary_resolves_to_content_dir_for_a_legacy_config() {
        let temp = base();
        let content = mkdir(&temp.path().join("content"));
        let config = legacy(&temp.path().join("data"), &content);
        let registry = RootRegistry::of(config.roots.list().to_vec()).unwrap();
        assert_eq!(registry.primary().local_path(), Some(content.as_path()));
        assert_eq!(config.main_content_root(), content);
    }

    #[test]
    fn explicit_a_missing_main_path_is_fatal_naming_roots_docs() {
        let temp = base();
        let missing = temp.path().join("missing");
        let data = temp.path().join("data");
        single(
            &explicit(
                &data,
                &temp.path().join("legacy"),
                [("docs", missing.clone())],
            ),
            Kind::PrimaryUnusable,
            "docs",
            &message("missing-explicit", "docs", &missing, &data),
        );
    }

    #[test]
    fn explicit_a_missing_extra_path_boots_and_roots_warnings_names_it_d13() {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let missing = temp.path().join("gone");
        let data = temp.path().join("data");
        let config = explicit(
            &data,
            &temp.path().join("legacy"),
            [("docs", main.clone()), ("extra", missing.clone())],
        );
        clean(&config, &main);
        assert_eq!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .join("\n"),
            message("unavailable", "extra", &missing, &data)
        );
    }

    #[test]
    fn explicit_nested_roots_are_refused_naming_ancestor_and_descendant() {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let nested = mkdir(&main.join("sub"));
        let config = explicit(
            &temp.path().join("data"),
            &temp.path().join("legacy"),
            [("docs", main), ("inner", nested)],
        );
        let failure = ConfigBootInspector::require_content_dir(&config)
            .unwrap_err()
            .to_string();
        assert!(
            failure.contains("nested inside")
                && failure.contains("roots.inner")
                && failure.contains("roots.docs")
        );
    }

    #[test]
    fn explicit_a_root_equal_to_data_dir_is_refused() {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let data = mkdir(&temp.path().join("data"));
        single(
            &explicit(
                &data,
                &temp.path().join("legacy"),
                [("docs", main), ("extra", data.clone())],
            ),
            Kind::RootVsDataDir,
            "extra",
            &message("same-explicit", "extra", &data, &data),
        );
    }

    // A root strictly inside DATA_DIR warns in both arms, for every root except DATA_DIR/themes.
    // Refusing it only in the explicit arm made one `root add` on a legacy install whose
    // CONTENT_DIR sits inside DATA_DIR look like a fault the command had introduced. App state sits
    // directly in DATA_DIR, so nothing loops or is mis-served; the trap is that wiping DATA_DIR
    // takes the corpus with it, which is what the warning says.
    #[test]
    fn explicit_a_root_strictly_inside_data_dir_boots_with_a_warn_symmetrically_with_the_legacy_arm()
     {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let data = mkdir(&temp.path().join("data"));
        let inside = mkdir(&data.join("root"));
        let config = explicit(
            &data,
            &temp.path().join("legacy"),
            [("docs", main.clone()), ("extra", inside)],
        );
        clean(&config, &main);
        assert!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .iter()
                .any(|text| text.contains("roots.extra") && text.contains("is INSIDE DATA_DIR"))
        );
    }

    #[test]
    fn legacy_a_content_dir_inside_data_dir_gets_the_same_warning_and_main_is_not_special_about_it()
    {
        let temp = base();
        let data = mkdir(&temp.path().join("data"));
        let content = mkdir(&data.join("content"));
        let config = legacy(&data, &content);
        clean(&config, &content);
        assert!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .iter()
                .any(|text| text.contains("roots.docs") && text.contains("is INSIDE DATA_DIR"))
        );
    }

    #[test]
    fn explicit_data_dir_strictly_inside_a_root_stays_legal_it_feeds_that_roots_watcher_exclusion_in_c4()
     {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let data = mkdir(&main.join("data"));
        clean(
            &explicit(&data, &temp.path().join("legacy"), [("docs", main.clone())]),
            &main,
        );
    }

    #[test]
    fn explicit_a_nonexistent_data_dir_first_boot_validates_with_the_best_effort_fallback_nothing_escapes()
     {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        clean(
            &explicit(
                &temp.path().join("data-not-created-yet"),
                &temp.path().join("legacy"),
                [("docs", main.clone())],
            ),
            &main,
        );
    }

    #[test]
    fn explicit_two_extras_with_the_same_nonexistent_path_still_collide_via_the_declared_form_fallback_d13()
     {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let gone = temp.path().canonicalize().unwrap().join("gone");
        let data = temp.path().join("data");
        let config = explicit(
            &data,
            &temp.path().join("legacy"),
            [("docs", main), ("one", gone.clone()), ("two", gone.clone())],
        );
        single(
            &config,
            Kind::RootPair,
            "one,two",
            &format!(
                "roots.one and roots.two resolve to the same directory: {}",
                gone.display()
            ),
        );
        let expected = format!(
            "{}\n{}",
            message("unavailable", "one", &gone, &data),
            message("unavailable", "two", &gone, &data)
        );
        assert_eq!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .join("\n"),
            expected
        );
    }

    // An extra whose path does not exist still gets a comparable form, so it is judged against
    // DATA_DIR rather than skipped. Its verdict is the warning, not a refusal.
    #[test]
    fn explicit_a_nonexistent_extra_nested_inside_data_dir_still_participates_via_the_declared_form_fallback_d13()
     {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let data = mkdir(&temp.path().join("data"));
        let config = explicit(
            &data,
            &temp.path().join("legacy"),
            [("docs", main.clone()), ("extra", data.join("gone"))],
        );
        clean(&config, &main);
        assert!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .iter()
                .any(|text| text.contains("roots.extra") && text.contains("is INSIDE DATA_DIR"))
        );
    }

    #[test]
    fn explicit_the_validated_returned_path_is_roots_docss_never_the_ignored_legacy_content_dir() {
        let temp = base();
        let main = mkdir(&temp.path().join("docs"));
        let old = mkdir(&temp.path().join("legacy"));
        let config = explicit(&temp.path().join("data"), &old, [("docs", main.clone())]);
        clean(&config, &main);
        assert_eq!(config.main_content_root(), main);
    }

    #[test]
    fn a_missing_content_dir_fails_fast_with_a_message_naming_the_path() {
        let temp = base();
        let missing = temp.path().join("does-not-exist");
        let failure =
            ConfigBootInspector::require_content_dir(&legacy(&temp.path().join("data"), &missing))
                .unwrap_err()
                .to_string();
        assert!(failure.contains("CONTENT_DIR does not exist or is not a directory"));
        assert!(failure.contains(missing.to_str().unwrap()));
    }

    #[test]
    fn a_content_dir_that_is_a_regular_file_fails_fast_with_the_same_actionable_message() {
        let temp = base();
        let file = temp.path().join("pb-config.txt");
        fs::write(&file, "").unwrap();
        let failure =
            ConfigBootInspector::require_content_dir(&legacy(&temp.path().join("data"), &file))
                .unwrap_err()
                .to_string();
        assert!(failure.contains("CONTENT_DIR does not exist or is not a directory"));
        assert!(failure.contains(file.to_str().unwrap()));
    }

    #[test]
    fn an_existing_directory_passes_the_guard_and_is_returned() {
        let temp = base();
        clean(
            &legacy(&temp.path().with_file_name("data"), temp.path()),
            temp.path(),
        );
    }

    #[test]
    fn data_dir_equal_to_content_dir_fails_fast_app_owned_state_inside_the_watched_root_is_a_rebuild_loop()
     {
        let temp = base();
        let failure = ConfigBootInspector::require_content_dir(&legacy(temp.path(), temp.path()))
            .unwrap_err()
            .to_string();
        assert!(failure.contains("DATA_DIR and CONTENT_DIR must be different directories"));
        assert!(failure.contains(temp.path().to_str().unwrap()));
    }

    #[test]
    fn all_independent_refusals_preserve_primary_pair_data_and_bind_order() {
        let temp = base();
        let base = temp.path().canonicalize().unwrap();
        let data = mkdir(&base.join("data"));
        let mut config = explicit(
            &data,
            &base.join("legacy"),
            [
                ("zeta", data.clone()),
                ("docs", base.join("missing")),
                ("alpha", data.clone()),
            ],
        );
        config.host = "0.0.0.0".to_owned();
        let refusals = ConfigBootInspector::boot_refusals(&config).unwrap();
        let actual = refusals
            .iter()
            .map(|refusal| {
                format!(
                    "{:?}|{}|{}",
                    refusal.kind,
                    refusal
                        .roots
                        .iter()
                        .map(RootName::value)
                        .collect::<Vec<_>>()
                        .join(","),
                    refusal.message
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let expected = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/boot-inspector/refusal-order.txt"
        ));
        assert_eq!(expected.lines().count(), 5);
        assert_eq!(actual, expected.replace("@base@", base.to_str().unwrap()));
        assert_eq!(
            ConfigBootInspector::require_content_dir(&config)
                .unwrap_err()
                .to_string(),
            refusals[0].message
        );
    }

    #[test]
    fn explicit_warning_order_is_containment_backup_ignored_unavailable_then_globs() {
        let temp = base();
        let base = temp.path().canonicalize().unwrap();
        let data = mkdir(&base.join("data"));
        let docs = mkdir(&data.join("docs"));
        fs::write(data.join("roots.toml.bak"), "roots {}").unwrap();
        let mut config = explicit(
            &data,
            &base.join("ignored-content"),
            [
                ("zeta", data.join("zeta")),
                ("docs", docs),
                ("alpha", data.join("alpha")),
            ],
        );
        let mut roots = config.roots.list().to_vec();
        for root in &mut roots {
            root.editable = false;
            config
                .auth
                .agent_direct_commit_globs_by_root
                .insert(root.name.clone(), vec![format!("{}/**", root.name)]);
        }
        config.roots =
            Arc::new(RootsConfig::of(roots, RootsOrigin::Explicit, true, IndexSet::new()).unwrap());
        config.content_dir_source = ConfigSource::Env;
        let expected = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/boot-inspector/warning-order.txt"
        ));
        assert_eq!(expected.lines().count(), 10);
        assert_eq!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .join("\n")
                + "\n",
            expected.replace("@base@", base.to_str().unwrap())
        );
    }

    #[test]
    fn legacy_warnings_stop_after_containment_and_backup() {
        let temp = base();
        let data = mkdir(&temp.path().join("data"));
        let content = mkdir(&data.join("content"));
        fs::write(data.join("roots.toml.bak"), "roots {}").unwrap();
        let mut config = legacy(&data, &content);
        let mut roots = config.roots.list().to_vec();
        roots[0].editable = false;
        roots.push(Root::new(
            RootName::require("extra").unwrap(),
            RootBackend::Local {
                path: temp.path().join("missing-extra"),
            },
            false,
            HistoryMode::Off,
        ));
        config.roots = Arc::new(
            RootsConfig::of(roots, RootsOrigin::Synthesized, true, IndexSet::new()).unwrap(),
        );
        config.content_dir_source = ConfigSource::Env;
        config
            .auth
            .agent_direct_commit_globs
            .push("docs/**".to_owned());
        assert_eq!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .join("\n"),
            format!(
                "{}\n{}",
                message("containment", "docs", &content, &data),
                message("backup", "", &content, &data)
            )
        );
    }

    #[test]
    fn a_hand_built_dot_component_does_not_hide_aliased_app_state() {
        let temp = base();
        let docs = mkdir(&temp.path().join("docs"));
        let declared = docs.join(".");
        let data = mkdir(&docs.join("data"));
        let config = explicit(
            &data,
            &temp.path().join("legacy"),
            [("docs", declared.clone())],
        );
        single(
            &config,
            Kind::RootVsDataDir,
            "docs",
            &message("alias-explicit", "docs", &declared, &data),
        );
    }

    #[test]
    fn theme_directory_comparison_matches_the_jvm_corpus() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/boot-inspector/themes-jvm.tsv"
        ));
        assert_eq!(corpus.lines().count(), 12);
        let data = Path::new("/state");
        for line in corpus.lines() {
            let (relative, expected) = line.split_once('\t').unwrap();
            assert_eq!(
                ConfigBootInspector::is_themes_directory(&data.join(relative), data),
                expected == "true",
                "{relative:?}"
            );
        }
    }

    #[test]
    fn a_directly_constructed_object_config_reasserts_the_explicit_roots_refusal_at_the_boot_gate()
    {
        let config = PlainbaseConfig {
            storage: crate::StorageConfig {
                backend: StorageBackend::Object,
                endpoint: Some("https://acct.example.com".to_owned()),
                bucket: Some("docs".to_owned()),
                access_key_id: Some("k".to_owned()),
                secret_access_key: Some("s".to_owned()),
                ..crate::StorageConfig::default()
            },
            roots: Arc::new(
                RootsConfig::of(
                    vec![Root::new(
                        RootName::PRIMARY,
                        RootBackend::Local {
                            path: "/roots/docs".into(),
                        },
                        true,
                        HistoryMode::Off,
                    )],
                    RootsOrigin::Explicit,
                    true,
                    IndexSet::new(),
                )
                .unwrap(),
            ),
            ..PlainbaseConfig::new(
                "/roots/ignored".into(),
                "/data/plainbase".into(),
                "127.0.0.1".to_owned(),
                PlainbaseConfig::DEFAULT_PORT,
            )
        };
        let refusals = ConfigBootInspector::boot_refusals(&config).unwrap();
        let [refusal] = refusals.as_slice() else {
            panic!("expected a single refusal, got {refusals:?}");
        };
        assert!(
            refusal
                .message
                .contains("[roots] cannot be combined with storage.backend=object")
        );
    }

    #[test]
    fn object_mode_collects_all_missing_keys_without_filesystem_checks_or_blank_revalidation() {
        let temp = base();
        let mut config = explicit(
            &temp.path().join("missing-data"),
            &temp.path().join("missing-content"),
            [("docs", temp.path().join("missing-root"))],
        );
        config.storage.backend = StorageBackend::Object;
        let refusals = ConfigBootInspector::boot_refusals(&config).unwrap();
        assert_eq!(
            refusals
                .iter()
                .map(|r| r.message.as_str())
                .collect::<Vec<_>>(),
            [
                "[roots] cannot be combined with storage.backend=object in this release (ADR-0011 D10)",
                "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)",
                "storage.object.bucket is required when storage.backend=object",
                "PLAINBASE_S3_ACCESS_KEY_ID and PLAINBASE_S3_SECRET_ACCESS_KEY are required when storage.backend=object (secrets stay in env, never plainbase.toml)",
            ]
        );
        assert!(
            refusals
                .iter()
                .all(|r| r.kind == Kind::ObjectKeys && r.roots.is_empty())
        );
        assert!(
            ConfigBootInspector::roots_warnings(&config)
                .unwrap()
                .is_empty()
        );
        config.roots = Arc::new(RootsConfig::synthesized(
            &config.content_dir,
            &config.storage,
        ));
        config.storage.endpoint = Some(String::new());
        config.storage.bucket = Some(String::new());
        config.storage.access_key_id = Some(String::new());
        assert_eq!(
            ConfigBootInspector::boot_refusals(&config).unwrap()[0].message,
            MISSING_S3_CREDENTIALS_MESSAGE
        );
        config.storage.secret_access_key = Some(String::new());
        clean(&config, &config.content_dir);
        config.storage.access_key_id = None;
        single(
            &config,
            Kind::ObjectKeys,
            "",
            MISSING_S3_CREDENTIALS_MESSAGE,
        );
    }

    #[test]
    fn object_roots_in_hand_built_local_configs_return_typed_errors() {
        let temp = base();
        let object = Root::new(
            RootName::PRIMARY,
            RootBackend::Object {
                bucket: String::new(),
                prefix: String::new(),
            },
            false,
            HistoryMode::Off,
        );
        let mut config = legacy(&temp.path().join("data"), temp.path());
        config.roots = Arc::new(
            RootsConfig::of(vec![object], RootsOrigin::Explicit, true, IndexSet::new()).unwrap(),
        );
        assert!(matches!(
            ConfigBootInspector::boot_refusals(&config),
            Err(ConfigBootInspectionError::MissingLocalPath)
        ));
        assert!(matches!(
            ConfigBootInspector::require_content_dir(&config),
            Err(ConfigBootInspectionError::MissingLocalPath)
        ));
        let docs = Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: temp.path().to_owned(),
            },
            true,
            HistoryMode::Off,
        );
        let object = Root::new(
            RootName::require("extra").unwrap(),
            RootBackend::Object {
                bucket: String::new(),
                prefix: String::new(),
            },
            false,
            HistoryMode::Off,
        );
        config.roots = Arc::new(
            RootsConfig::of(
                vec![docs, object],
                RootsOrigin::Explicit,
                true,
                IndexSet::new(),
            )
            .unwrap(),
        );
        assert!(matches!(
            ConfigBootInspector::roots_warnings(&config),
            Err(ConfigBootInspectionError::MissingLocalPath)
        ));
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        use std::os::unix::fs::{PermissionsExt, symlink};

        struct PermissionsRestore(PathBuf, fs::Permissions);

        impl PermissionsRestore {
            fn set(path: &Path, mode: u32) -> Self {
                let restore = Self(path.to_owned(), fs::metadata(path).unwrap().permissions());
                fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
                restore
            }
        }

        impl Drop for PermissionsRestore {
            fn drop(&mut self) {
                let _ = fs::set_permissions(&self.0, self.1.clone());
            }
        }

        #[test]
        fn filesystem_error_messages_match_the_jvm_corpus() {
            let corpus = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/boot-inspector/path-errors-jvm.tsv"
            ));
            assert_eq!(corpus.lines().count(), 3);
            let temp = base();
            let base = temp.path().canonicalize().unwrap();
            fs::write(base.join("file"), "").unwrap();
            symlink("loop", base.join("loop")).unwrap();
            for line in corpus.lines() {
                let (relative, expected) = line.split_once('\t').unwrap();
                let path = base.join(relative);
                let error = path.canonicalize().unwrap_err();
                assert_eq!(
                    canonicalization_message(&path, &error),
                    expected.replace("@base@", base.to_str().unwrap())
                );
            }
            let denied = io::Error::from_raw_os_error(rustix::io::Errno::ACCESS.raw_os_error());
            assert_eq!(
                canonicalization_message(&base, &denied),
                base.to_str().unwrap()
            );
        }

        #[test]
        fn canonicalization_message_distinguishes_eacces_eperm_and_einval() {
            for (errno, expected) in [
                (rustix::io::Errno::ACCESS, "P"),
                (rustix::io::Errno::PERM, "P: Operation not permitted"),
                (rustix::io::Errno::INVAL, "P: Invalid argument"),
            ] {
                let error = io::Error::from_raw_os_error(errno.raw_os_error());
                assert_eq!(canonicalization_message(Path::new("P"), &error), expected);
            }
        }

        #[test]
        fn non_unicode_path_messages_use_the_jvm_replacement_boundaries() {
            let corpus = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/boot-inspector/path-bytes-jvm.tsv"
            ));
            assert_eq!(corpus.lines().count(), 4);
            let temp = base();
            for line in corpus.lines() {
                let (hex, expected) = line.split_once('\t').unwrap();
                let bytes = hex
                    .as_bytes()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                    .collect();
                let path = temp.path().join(OsString::from_vec(bytes));
                assert!(path_text(&path).ends_with(expected));
                let config = legacy(&temp.path().join("data"), &path);
                let refusals = ConfigBootInspector::boot_refusals(&config).unwrap();
                assert!(refusals[0].message.ends_with(expected));
            }
        }

        #[test]
        fn explicit_a_content_root_symlink_to_data_dir_themes_is_refused_with_its_real_path() {
            let temp = base();
            let main = mkdir(&temp.path().join("docs"));
            let data = mkdir(&temp.path().join("data"));
            let themes = mkdir(&data.join("themes"));
            let link = temp.path().join("themes-link");
            symlink(&themes, &link).unwrap();
            single(
                &explicit(
                    &data,
                    &temp.path().join("legacy"),
                    [("docs", main), ("extra", link)],
                ),
                Kind::RootVsDataDir,
                "extra",
                &message("themes-explicit", "extra", &themes, &data),
            );
        }

        #[test]
        fn explicit_a_duplicate_path_via_a_symlink_is_refused_to_real_path_catches_it() {
            let temp = base();
            let main = mkdir(&temp.path().join("docs"));
            let link = temp.path().join("docs-link");
            symlink(&main, &link).unwrap();
            single(
                &explicit(
                    &temp.path().join("data"),
                    &temp.path().join("legacy"),
                    [("docs", main.clone()), ("twin", link)],
                ),
                Kind::RootPair,
                "docs,twin",
                &format!(
                    "roots.docs and roots.twin resolve to the same directory: {}",
                    main.display()
                ),
            );
        }

        // The half that stays fatal: DATA_DIR physically inside a root but declared through an
        // alias dodges the store's lexical DATA_DIR exclusion, so app state would be indexed and
        // served as content. The legacy arm refuses it with the same key as the explicit arm.
        #[test]
        fn legacy_data_dir_inside_content_dir_only_via_a_symlink_aliased_declaration_is_refused_as_in_the_explicit_arm()
         {
            let temp = base();
            let docs = mkdir(&temp.path().join("docs"));
            let link = temp.path().canonicalize().unwrap().join("docs-link");
            symlink(&docs, &link).unwrap();
            let data = mkdir(&docs.join("data"));
            single(
                &legacy(&data, &link),
                Kind::RootVsDataDir,
                "docs",
                &message("alias-legacy", "docs", &link, &data),
            );
        }

        #[test]
        fn explicit_data_dir_inside_a_root_only_via_a_symlink_aliased_declaration_is_refused_the_exclusion_is_lexical()
         {
            let temp = base();
            let docs = mkdir(&temp.path().join("docs"));
            let link = temp.path().canonicalize().unwrap().join("docs-link");
            symlink(&docs, &link).unwrap();
            let data = mkdir(&docs.join("data"));
            // On disk DATA_DIR sits inside the root, but the root is declared through the symlink,
            // so the store's lexical DATA_DIR exclusion would never match and app state would be
            // indexed.
            single(
                &explicit(&data, &temp.path().join("legacy"), [("docs", link.clone())]),
                Kind::RootVsDataDir,
                "docs",
                &message("alias-explicit", "docs", &link, &data),
            );
        }

        #[test]
        fn explicit_a_missing_data_dir_declared_through_a_symlinked_ancestor_into_a_root_is_refused_first_boot()
         {
            let temp = base();
            let docs = mkdir(&temp.path().join("docs"));
            let alias = temp.path().canonicalize().unwrap().join("alias");
            symlink(&docs, &alias).unwrap();
            // DATA_DIR does not exist yet. A plain normalize would keep the alias form and miss the
            // nesting, and the DATA_DIR lock would then create the data dir physically inside the
            // served tree. The best-effort canonicalization resolves the existing symlinked ancestor.
            let data = alias.join("data");
            single(
                &explicit(&data, &temp.path().join("legacy"), [("docs", docs.clone())]),
                Kind::RootVsDataDir,
                "docs",
                &message("alias-explicit", "docs", &docs, &data),
            );
            assert!(!data.exists());
        }

        #[test]
        fn synthesized_a_content_dir_that_exists_but_cannot_be_traversed_is_fatal_like_the_explicit_main_it_mirrors()
         {
            let temp = base();
            // Without this guard the two arms would raise a primary fault on different conditions,
            // so `plainbase root add` on a legacy install would blame itself for this permission fault.
            let content = mkdir(&temp.path().join("content"));
            let _restore = PermissionsRestore::set(&content, 0o444);
            // Running as root: the permission drop is inert.
            if access(&content, Access::EXEC_OK).is_ok() {
                return;
            }
            let data = temp.path().join("data");
            single(
                &legacy(&data, &content),
                Kind::PrimaryUnusable,
                "docs",
                &message("permissions-legacy", "docs", &content, &data),
            );
        }

        #[test]
        fn explicit_an_unreadable_extra_still_participates_in_the_duplicate_check_without_a_collision_it_boots_with_the_warn()
         {
            let temp = base();
            let main = mkdir(&temp.path().join("docs"));
            let locked = mkdir(&temp.path().join("locked"));
            let _restore = PermissionsRestore::set(&locked, 0);
            // Running as root: the permission drop is inert, so the case is unprovable.
            if access(&locked, Access::READ_OK).is_ok() {
                return;
            }
            let data = temp.path().join("data");
            // Two roots declaring the unreadable path still collide through the declared form.
            single(
                &explicit(
                    &data,
                    &temp.path().join("legacy"),
                    [
                        ("docs", main.clone()),
                        ("one", locked.clone()),
                        ("two", locked.clone()),
                    ],
                ),
                Kind::RootPair,
                "one,two",
                &format!(
                    "roots.one and roots.two resolve to the same directory: {}",
                    locked.display()
                ),
            );
            // Without a collision it boots, and the warning names the unreadable extra rather than
            // skipping it silently.
            let config = explicit(
                &data,
                &temp.path().join("legacy"),
                [("docs", main.clone()), ("extra", locked.clone())],
            );
            clean(&config, &main);
            assert_eq!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .join("\n"),
                message("unavailable", "extra", &locked, &data)
            );
        }

        #[test]
        fn explicit_a_read_only_unsearchable_extra_counts_as_unavailable_and_gets_the_d13_warn() {
            let temp = base();
            let main = mkdir(&temp.path().join("docs"));
            let readonly = mkdir(&temp.path().join("readonly"));
            let _restore = PermissionsRestore::set(&readonly, 0o444);
            // Running as root: the permission drop is inert.
            if access(&readonly, Access::EXEC_OK).is_ok() {
                return;
            }
            let data = temp.path().join("data");
            let config = explicit(
                &data,
                &temp.path().join("legacy"),
                [("docs", main.clone()), ("extra", readonly.clone())],
            );
            clean(&config, &main);
            assert_eq!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .join("\n"),
                message("unavailable", "extra", &readonly, &data)
            );
        }

        #[test]
        fn explicit_a_main_directory_missing_the_read_bit_or_the_execute_bit_fails_fast_via_the_permission_guard()
         {
            // Two halves of one guard: execute-only (unreadable) and read-only (unsearchable; a
            // directory needs x to be traversed, so a scan over it would die mid-walk).
            for mode in cases("permission") {
                let temp = base();
                let main = mkdir(&temp.path().join("docs"));
                let mode = u32::from_str_radix(mode, 8).unwrap();
                let _restore = PermissionsRestore::set(&main, mode);
                let denied = if mode == 0o111 {
                    Access::READ_OK
                } else {
                    Access::EXEC_OK
                };
                // Running as root: the permission drop is inert.
                if access(&main, denied).is_ok() {
                    continue;
                }
                let data = temp.path().join("data");
                single(
                    &explicit(&data, &temp.path().join("legacy"), [("docs", main.clone())]),
                    Kind::PrimaryUnusable,
                    "docs",
                    &message("permissions-explicit", "docs", &main, &data),
                );
            }
        }

        // An unsearchable parent trips the existence guard as a refusal, not a raw I/O error. If the
        // path changes during canonicalization, the primary is recorded as unusable; that race
        // branch stays untested by design.
        #[test]
        fn explicit_a_main_path_under_an_unsearchable_parent_fails_via_the_existence_guard_never_a_raw_io_exception()
         {
            let temp = base();
            let locked = mkdir(&temp.path().join("locked"));
            let main = mkdir(&locked.join("docs"));
            let _restore = PermissionsRestore::set(&locked, 0);
            // Running as root: the permission drop is inert.
            if access(&locked, Access::READ_OK).is_ok() {
                return;
            }
            let data = temp.path().join("data");
            single(
                &explicit(&data, &temp.path().join("legacy"), [("docs", main.clone())]),
                Kind::PrimaryUnusable,
                "docs",
                &message("missing-explicit", "docs", &main, &data),
            );
        }

        #[test]
        fn repeated_inspection_observes_symlink_retargeting_and_extra_availability() {
            let temp = base();
            let docs = mkdir(&temp.path().join("docs"));
            let extra = mkdir(&temp.path().join("extra"));
            let link = temp.path().join("link");
            symlink(&extra, &link).unwrap();
            let config = explicit(
                &temp.path().join("data"),
                &temp.path().join("legacy"),
                [("docs", docs.clone()), ("extra", link.clone())],
            );
            clean(&config, &docs);
            fs::remove_file(&link).unwrap();
            symlink(&docs, &link).unwrap();
            assert_eq!(
                ConfigBootInspector::boot_refusals(&config).unwrap()[0].kind,
                Kind::RootPair
            );
            fs::remove_file(&link).unwrap();
            assert!(
                ConfigBootInspector::boot_refusals(&config)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                ConfigBootInspector::roots_warnings(&config).unwrap().len(),
                1
            );
            fs::create_dir(&link).unwrap();
            assert!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .is_empty()
            );
        }

        #[test]
        fn backup_observations_follow_only_regular_files_and_refresh_each_call() {
            let temp = base();
            let data = mkdir(&temp.path().join("data"));
            let config = legacy(&data, temp.path());
            let backup = data.join("roots.toml.bak");
            assert!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .is_empty()
            );
            fs::create_dir(&backup).unwrap();
            assert!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .is_empty()
            );
            fs::remove_dir(&backup).unwrap();
            fs::write(data.join("regular-file"), "").unwrap();
            for (kind, target) in [
                ("through a regular file", data.join("regular-file/saved")),
                ("to itself", backup.clone()),
            ] {
                symlink(&target, &backup).unwrap();
                let warnings = ConfigBootInspector::roots_warnings(&config);
                assert!(
                    matches!(&warnings, Ok(warnings) if warnings.is_empty()),
                    "backup link {kind}: {warnings:?}"
                );
                fs::remove_file(&backup).unwrap();
            }
            symlink(data.join("absent"), &backup).unwrap();
            assert!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .is_empty()
            );
            fs::write(data.join("absent"), "roots {}").unwrap();
            assert_eq!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .join("\n"),
                message("backup", "", temp.path(), &data)
            );
            fs::remove_file(&backup).unwrap();
            assert!(
                ConfigBootInspector::roots_warnings(&config)
                    .unwrap()
                    .is_empty()
            );
            fs::write(&backup, "roots {}").unwrap();
            assert_eq!(
                ConfigBootInspector::roots_warnings(&config).unwrap().len(),
                1
            );
        }

        #[test]
        fn an_uninspectable_backup_link_refuses_on_loads_that_skip_the_managed_file() {
            let temp = base();
            let data = mkdir(&temp.path().join("data"));
            let content = mkdir(&temp.path().join("content"));
            let locked = mkdir(&temp.path().join("locked"));
            fs::write(locked.join("saved"), "[roots]\n").unwrap();
            let backup = data.join("roots.toml.bak");
            symlink(locked.join("saved"), &backup).unwrap();
            let env = indexmap::IndexMap::from([
                ("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned()),
                (
                    "CONTENT_DIR".to_owned(),
                    content.to_str().unwrap().to_owned(),
                ),
            ]);
            let _restore = PermissionsRestore::set(&locked, 0);
            // Running as root: the permission drop is inert.
            if backup.metadata().is_ok() {
                eprintln!("permission drop did not prevent following the backup link");
                return;
            }
            let loads = [
                (
                    "environment-only",
                    crate::ConfigLoader::from_env(&env, temp.path()).unwrap(),
                ),
                (
                    "candidate",
                    crate::ConfigLoader::from_env_and_candidate_roots(
                        None,
                        &env,
                        temp.path(),
                        temp.path(),
                    )
                    .unwrap(),
                ),
            ];
            for (load, config) in loads {
                let Err(error) = ConfigBootInspector::roots_warnings(&config) else {
                    panic!("the {load} load returned warnings instead of refusing");
                };
                let prefix = format!("{} cannot be read: ", backup.to_str().unwrap());
                assert!(error.to_string().starts_with(&prefix), "{error}");
                assert!(matches!(
                    &error,
                    ConfigBootInspectionError::ManagedRoots(ManagedRootsLoadError::Io { path, source })
                        if path == &backup && source.kind() == io::ErrorKind::PermissionDenied
                ));
            }
        }
    }
}
