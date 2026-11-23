//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ConfigDecoder.kt`.

use std::fmt;
use std::path::{Path, PathBuf};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::{
    kt,
    root::{HistoryMode, Root, RootBackend, RootName},
};

use crate::config_boot_inspector::path_text;
use crate::{
    ConfigInput, ConfigInputCatalog, ConfigInputProvenance, ConfigInputRecord,
    ConfigInputRecordError, ConfigRootProvenance, ConfigValuePolicy, IgnoredInputReason,
    InputPathBase, InputSource, InputValue, InputVerification, PlainbaseConfig, ResolvedStatePaths,
    RootField, RootLeaf, RootPolicy, Setting, StatePathSource, StatePathsError, StorageBackend,
    TomlNode, TomlTable, TomlTree, TomlValue, invocation_path, resolve_state_paths,
};

/// Parsed operator and managed inputs, with the origin to record for managed roots.
#[derive(Debug)]
pub struct ConfigSources {
    pub operator: TomlTree,
    pub managed: TomlTree,
    pub managed_source: InputSource,
    pub verification: InputVerification,
}

impl ConfigSources {
    /// Creates the ordinary file sources. Candidate and environment-only loaders set their own origin or verification.
    pub fn new(operator: TomlTree, managed: TomlTree) -> Self {
        Self {
            operator,
            managed,
            managed_source: InputSource::ManagedFile,
            verification: InputVerification::ResolvedUnverifiedExternalDependencies,
        }
    }
}

/// Typed selection and provenance for one decode. Callers choose which file reads must be eager.
pub struct DecoderInputs<'a> {
    environment: &'a IndexMap<String, String>,
    file: FileInputs<'a>,
    cwd: &'a Path,
    selected: IndexMap<Setting, InputSource>,
    root_records: IndexMap<RootName, Vec<ConfigInputRecord>>,
    policies: IndexMap<RootName, ConfigInputRecord>,
    path_bases: IndexMap<Setting, InputPathBase>,
    paths: Option<ResolvedStatePaths>,
}

impl fmt::Debug for DecoderInputs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Configuration is still unclassified here and can contain credentials.
        f.debug_struct("DecoderInputs").finish_non_exhaustive()
    }
}

impl<'a> DecoderInputs<'a> {
    /// Starts decoding from the captured environment, operator document and invocation directory.
    pub fn new(
        environment: &'a IndexMap<String, String>,
        file: &'a TomlTree,
        cwd: &'a Path,
    ) -> Self {
        Self {
            environment,
            file: FileInputs::new(file),
            cwd,
            selected: IndexMap::new(),
            root_records: IndexMap::new(),
            policies: IndexMap::new(),
            path_bases: IndexMap::new(),
            paths: None,
        }
    }

    /// Returns typed and literal access to the operator document for theme and root decoding.
    pub fn file(&self) -> FileInputs<'a> {
        self.file
    }

    /// Returns the environment value, including an explicitly empty value.
    pub fn env(&self, setting: Setting) -> Option<&'a str> {
        ConfigInputCatalog::environment(self.environment, setting)
    }

    /// Reads the selected file key as text, with the JVM scalar coercions.
    pub fn string(&self, setting: Setting) -> Result<Option<&'a str>, DecoderInputError> {
        self.file.string(file_path(setting)?)
    }

    /// Reads the selected file key as a range-checked 32-bit integer.
    pub fn int(&self, setting: Setting) -> Result<Option<i32>, DecoderInputError> {
        self.file.int(file_path(setting)?)
    }

    /// Reads the selected file key as an ordered list of strings.
    pub fn list(&self, setting: Setting) -> Result<Option<Vec<String>>, DecoderInputError> {
        self.file.list(file_path(setting)?)
    }

    /// Reads the file's strict boolean tokens using the catalog path as the diagnostic label.
    pub fn file_bool(&self, setting: Setting) -> Result<Option<bool>, DecoderInputError> {
        let path = file_path(setting)?;
        self.file.bool_strict(path, path)
    }

    /// Reads the environment's strict boolean tokens using the environment name as the diagnostic label.
    pub fn bool(&self, setting: Setting) -> Result<Option<bool>, DecoderInputError> {
        self.env(setting)
            .map(|raw| parse_boolean(raw, env_name(setting)?))
            .transpose()
    }

    /// Reads a signed 64-bit decimal environment integer.
    pub fn long(&self, setting: Setting) -> Result<Option<i64>, DecoderInputError> {
        self.env(setting)
            .map(|raw| {
                let name = env_name(setting)?;
                // Kotlin's trim and decimal digit handling differ from Rust's.
                kt::to_long_or_null(kt::trim(raw)).ok_or_else(|| {
                    DecoderInputError::EnvironmentInteger {
                        name,
                        raw: raw.to_owned(),
                    }
                })
            })
            .transpose()
    }

    /// Resolves a selected path lexically against the captured invocation directory and records its base.
    pub fn path(&mut self, setting: Setting, raw: &str) -> Result<PathBuf, DecoderInputError> {
        // Unix Path.of rejects NUL. Resolving relative paths never follows links or consults the process CWD.
        if raw.contains('\0') {
            return Err(StatePathsError::InvalidPath {
                input: raw.to_owned(),
            }
            .into());
        }
        let path = Path::new(raw);
        self.path_bases.insert(setting, invocation_base(path));
        Ok(invocation_path(path, self.cwd))
    }

    /// Records theme presence before validation so a rejected value still has its file origin.
    pub fn theme_present(&mut self, setting: Setting) -> Result<bool, DecoderInputError> {
        let present = self.file.has_path(file_path(setting)?);
        self.selected.insert(setting, file_source(present));
        Ok(present)
    }

    /// Records a root's direct-commit policy for the final provenance snapshot.
    pub fn policy(
        &mut self,
        root: &RootName,
        globs: &[String],
        present: bool,
    ) -> Result<(), ConfigInputRecordError> {
        let record = ConfigInputRecord::new(
            ConfigInput::RootPolicy(RootPolicy { root: root.clone() }),
            file_source(present),
            InputValue::TextList(globs.to_vec()),
            InputPathBase::None,
            None,
        )?;
        self.policies.insert(root.clone(), record);
        Ok(())
    }

    /// Records every effective root leaf, using the supplied origin only for explicitly selected fields.
    pub fn root(
        &mut self,
        root: &Root,
        fields: &IndexSet<RootField>,
        source: InputSource,
        path_base: InputPathBase,
    ) -> Result<(), ConfigInputRecordError> {
        self.root_records
            .entry(root.name.clone())
            .or_default()
            .extend(root_records(root, fields, source, &path_base)?);
        Ok(())
    }

    /// Picks environment, file or default in that order and records the source of the selected input.
    pub fn pick<T>(
        &mut self,
        setting: Setting,
        from_env: Option<T>,
        from_file: impl FnOnce(&Self) -> Result<Option<T>, DecoderInputError>,
        default: T,
    ) -> Result<T, DecoderInputError> {
        // Reading a shadowed file key would make its invalid value refuse an otherwise valid configuration.
        if let Some(value) = from_env {
            self.selected.insert(setting, InputSource::Environment);
            return Ok(value);
        }
        let fallback = from_file(self)?;
        self.selected
            .insert(setting, file_source(fallback.is_some()));
        Ok(fallback.unwrap_or(default))
    }

    /// Selects a size with the JVM distinction between invalid environment values and nonpositive file values.
    pub fn positive_size(
        &mut self,
        setting: Setting,
        default: i64,
    ) -> Result<i64, DecoderInputError> {
        let from_env = self.long(setting)?;
        if let Some(value) = from_env.filter(|&value| value <= 0) {
            return Err(DecoderInputError::NonpositiveSize {
                name: env_name(setting)?,
                value,
            });
        }
        let selected = self.pick(
            setting,
            from_env,
            |inputs| inputs.file.long(file_path(setting)?),
            default,
        )?;
        // A file value can yield the default size while retaining its file origin.
        Ok(if selected > 0 { selected } else { default })
    }

    /// Records only presence. Ignored S3 inputs must never enter a typed getter.
    pub fn record_presence(&mut self, setting: Setting) -> InputSource {
        let source = if self.env(setting).is_some() {
            InputSource::Environment
        } else {
            file_source(
                setting
                    .file_path()
                    .is_some_and(|path| self.file.has_path(path)),
            )
        };
        self.selected.insert(setting, source);
        source
    }

    /// Selects the state directory and records whether DATA_DIR or HOME supplied its base.
    pub fn state_paths(&mut self) -> Result<PathBuf, DecoderInputError> {
        let resolved = resolve_state_paths(self.environment, self.cwd)?;
        let setting = match resolved.source {
            StatePathSource::DataDirEnv => {
                let raw = self
                    .env(Setting::DataDir)
                    .ok_or(DecoderInputError::RequiredValue)?;
                self.path_bases
                    .insert(Setting::DataDir, invocation_base(Path::new(raw)));
                Setting::DataDir
            }
            StatePathSource::HomeEnv => Setting::Home,
        };
        self.selected.insert(setting, InputSource::Environment);
        let data_dir = resolved.data_dir.clone();
        self.paths = Some(resolved);
        Ok(data_dir)
    }

    /// Builds the effective settings, root leaves and policies in catalog and root order.
    pub fn provenance(
        mut self,
        config: &PlainbaseConfig,
        sources: &ConfigSources,
    ) -> Result<ConfigInputProvenance, DecoderInputError> {
        let resolved = self
            .paths
            .as_ref()
            .ok_or(DecoderInputError::RequiredValue)?;
        let mut records = Vec::new();
        for &input in Setting::ENTRIES {
            if input == Setting::Home && !self.selected.contains_key(&input) {
                continue;
            }
            let source = self
                .selected
                .get(&input)
                .copied()
                .unwrap_or(InputSource::Default);
            let reason = ignored_reason(input, config);
            // Provenance comes from the selection seam. An effective value can equal its default.
            let value = if reason.is_some() {
                InputValue::Presence(source != InputSource::Default)
            } else {
                self.effective_value(input, config)
            };
            records.push(ConfigInputRecord::new(
                ConfigInput::Setting(input),
                source,
                value,
                self.path_base(input, resolved)?,
                reason,
            )?);
        }

        let mut origins = Vec::new();
        for (rank, root) in config.roots.list().iter().enumerate() {
            let is_primary = root.name == RootName::PRIMARY;
            let source = if config.roots.managed.contains(&root.name) {
                sources.managed_source
            } else if !is_primary || config.roots.primary_declared {
                InputSource::OperatorFile
            } else {
                InputSource::Default
            };
            if let Some(leaves) = self.root_records.swap_remove(&root.name) {
                records.extend(leaves);
            } else {
                let authority = match config.storage.backend {
                    StorageBackend::Local => Setting::ContentDir,
                    StorageBackend::Object => Setting::StorageBackend,
                };
                records.extend(root_records(
                    root,
                    &IndexSet::new(),
                    source,
                    &InputPathBase::Derived(ConfigInput::Setting(authority)),
                )?);
            }
            origins.push(ConfigRootProvenance {
                name: root.name.clone(),
                rank: i32::try_from(rank).map_err(|_| DecoderInputError::RootRank)?,
                source,
                declared_primary: is_primary && config.roots.primary_declared,
            });
        }
        // Root list order is authoritative for both leaf groups and policies, regardless of registration order.
        records.extend(
            config
                .roots
                .list()
                .iter()
                .filter_map(|root| self.policies.swap_remove(&root.name)),
        );
        Ok(ConfigInputProvenance::new(
            records,
            sources.verification,
            resolved.invocation_cwd.clone(),
            resolved.path_mode().to_owned(),
            origins,
        ))
    }

    fn path_base(
        &self,
        input: Setting,
        resolved: &ResolvedStatePaths,
    ) -> Result<InputPathBase, DecoderInputError> {
        use Setting::*;
        match input {
            DataDir if resolved.source == StatePathSource::HomeEnv => {
                Ok(InputPathBase::Derived(ConfigInput::Setting(Home)))
            }
            DataDir | ContentDir => {
                self.path_bases
                    .get(&input)
                    .cloned()
                    .ok_or(DecoderInputError::MissingPathBase {
                        key: if input == DataDir {
                            "DATA_DIR"
                        } else {
                            "CONTENT_DIR"
                        },
                    })
            }
            ThemeLight | ThemeDark => Ok(InputPathBase::DataDir),
            _ => Ok(InputPathBase::None),
        }
    }

    fn effective_value(&self, input: Setting, config: &PlainbaseConfig) -> InputValue {
        use Setting::*;
        match input {
            DataDir => path_value(&config.data_dir),
            Home => config
                .data_dir
                .parent()
                .map_or_else(|| InputValue::Text("null".to_owned()), path_value),
            ContentDir => path_value(&config.content_dir),
            Host => InputValue::Text(config.host.clone()),
            Port => InputValue::Integer(i64::from(config.port)),
            MaxWriteBodyBytes => InputValue::Integer(config.max_write_body_bytes),
            MaxAssetBytes => InputValue::Integer(config.max_asset_bytes),
            GitEnabled => config
                .git
                .enabled
                .map_or(InputValue::Absent, InputValue::Bool),
            GitAuthorName => InputValue::Text(config.git.author_name.clone()),
            GitAuthorEmail => InputValue::Text(config.git.author_email.clone()),
            AuthMode => InputValue::Text(config.auth.mode.name().to_ascii_lowercase()),
            TrustedProxy => InputValue::TextList(config.auth.trusted_proxy_cidrs.clone()),
            InsecureHttp => InputValue::Bool(config.auth.insecure_http),
            ProxySecret => InputValue::Presence(config.auth.proxy_secret.is_some()),
            ProxyIdentityHeader => InputValue::Text(config.auth.proxy_identity_header.clone()),
            AgentDirectCommitGlobs => {
                InputValue::TextList(if self.policies.contains_key(&RootName::PRIMARY) {
                    Vec::new()
                } else {
                    config.auth.agent_direct_commit_globs.clone()
                })
            }
            McpAllowedHosts => InputValue::TextList(config.auth.mcp_allowed_hosts.clone()),
            McpAllowedOrigins => InputValue::TextList(config.auth.mcp_allowed_origins.clone()),
            StorageBackend => InputValue::Text(config.storage.backend.name().to_ascii_lowercase()),
            S3Endpoint => config.storage.endpoint.as_deref().map_or_else(
                || InputValue::Presence(self.selected.get(&input) != Some(&InputSource::Default)),
                safe_endpoint,
            ),
            S3Bucket => optional_text(config.storage.bucket.as_deref()),
            S3Region => InputValue::Text(config.storage.region.clone()),
            S3Prefix => InputValue::Text(config.storage.prefix.clone()),
            S3PathStyle => InputValue::Bool(config.storage.path_style),
            S3PollSeconds => InputValue::Integer(config.storage.poll_seconds),
            S3AccessKeyId => InputValue::Presence(config.storage.access_key_id.is_some()),
            S3SecretAccessKey => InputValue::Presence(config.storage.secret_access_key.is_some()),
            Theme | ThemeLight | ThemeDark => {
                if let Some(rejection) = config
                    .theme
                    .rejections
                    .iter()
                    .find(|rejection| Some(rejection.key.as_str()) == input.file_path())
                {
                    return InputValue::ThemeRejection {
                        reason: rejection.reason,
                        value_type: rejection.value_type.clone(),
                    };
                }
                let leaf = match input {
                    ThemeLight => config.theme.selection.light.as_ref(),
                    ThemeDark => config.theme.selection.dark.as_ref(),
                    _ => None,
                };
                optional_text(leaf.map(|leaf| leaf.value()))
            }
        }
    }
}

fn invocation_base(path: &Path) -> InputPathBase {
    if path.is_absolute() {
        InputPathBase::None
    } else {
        InputPathBase::OriginalCwd
    }
}

fn file_source(present: bool) -> InputSource {
    if present {
        InputSource::OperatorFile
    } else {
        InputSource::Default
    }
}

fn file_path(setting: Setting) -> Result<&'static str, DecoderInputError> {
    setting.file_path().ok_or(DecoderInputError::RequiredValue)
}

fn env_name(setting: Setting) -> Result<&'static str, DecoderInputError> {
    setting.env_name().ok_or(DecoderInputError::RequiredValue)
}

fn path_value(path: &Path) -> InputValue {
    InputValue::Text(path_text(path).into_owned())
}

fn optional_text(text: Option<&str>) -> InputValue {
    text.map_or(InputValue::Absent, |value| {
        InputValue::Text(value.to_owned())
    })
}

fn root_records(
    root: &Root,
    fields: &IndexSet<RootField>,
    source: InputSource,
    path_base: &InputPathBase,
) -> Result<Vec<ConfigInputRecord>, ConfigInputRecordError> {
    RootField::ENTRIES
        .into_iter()
        .map(|field| {
            let value = match field {
                RootField::Backend => InputValue::Text(
                    match root.backend {
                        RootBackend::Local { .. } => "local",
                        RootBackend::Object { .. } => "object",
                    }
                    .to_owned(),
                ),
                RootField::Path => root.local_path().map_or(InputValue::Absent, path_value),
                RootField::Editable => InputValue::Bool(root.editable),
                RootField::History => InputValue::Text(root.history.name().to_ascii_lowercase()),
                RootField::DisplayName => optional_text(root.display_name.as_deref()),
                RootField::Includes => root
                    .includes
                    .clone()
                    .map_or(InputValue::Absent, InputValue::TextList),
                RootField::Excludes => InputValue::TextList(root.excludes.clone()),
                RootField::FolderLabels => InputValue::Labels(root.folder_labels.clone()),
                RootField::DiscussionsEnabled => InputValue::Bool(root.discussions_enabled),
            };
            ConfigInputRecord::new(
                ConfigInput::RootLeaf(RootLeaf {
                    root: root.name.clone(),
                    root_field: field,
                }),
                if fields.contains(&field) {
                    source
                } else {
                    InputSource::Default
                },
                value,
                if field == RootField::Path {
                    path_base.clone()
                } else {
                    InputPathBase::None
                },
                None,
            )
        })
        .collect()
}

fn ignored_reason(input: Setting, config: &PlainbaseConfig) -> Option<IgnoredInputReason> {
    use Setting::*;
    match input {
        ContentDir if config.storage.backend == crate::StorageBackend::Object => {
            Some(IgnoredInputReason::ObjectStorage)
        }
        ContentDir if config.roots.primary_declared => Some(IgnoredInputReason::DeclaredPrimary),
        S3Endpoint | S3Bucket | S3Region | S3Prefix | S3PathStyle | S3PollSeconds
        | S3AccessKeyId | S3SecretAccessKey
            if config.storage.backend == crate::StorageBackend::Local =>
        {
            Some(IgnoredInputReason::LocalStorage)
        }
        ProxySecret | ProxyIdentityHeader if config.auth.mode != crate::AuthMode::Proxy => {
            Some(IgnoredInputReason::NonProxyAuth)
        }
        GitAuthorName | GitAuthorEmail
            if !config
                .roots
                .list()
                .iter()
                .any(|root| can_use_history(root, config)) =>
        {
            Some(IgnoredInputReason::HistoryDisabled)
        }
        _ => None,
    }
}

fn can_use_history(root: &Root, config: &PlainbaseConfig) -> bool {
    match root.history {
        HistoryMode::Native => true,
        HistoryMode::Off => false,
        HistoryMode::Auto => match config.storage.backend {
            StorageBackend::Object => config.git.enabled == Some(true),
            StorageBackend::Local => config.git.enabled != Some(false),
        },
    }
}

fn safe_endpoint(raw: &str) -> InputValue {
    // Only a service origin is safe to retain. User info, queries, fragments and object paths may carry secrets.
    let plain_origin = raw.split_once("://").is_some_and(|(_, rest)| {
        !rest.contains(['@', '?', '#'])
            && rest.split_once('/').is_none_or(|(_, path)| path.is_empty())
    });
    if plain_origin && ConfigValuePolicy::is_absolute_http_url(raw) {
        InputValue::ServiceOrigin(raw.to_owned())
    } else {
        InputValue::WithheldSensitiveEndpoint(true)
    }
}

/// Splits environment list syntax, preserving member order and duplicates.
pub fn to_comma_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(kt::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Validates a boolean token with a caller-supplied diagnostic label.
pub fn parse_boolean(raw: &str, label: &str) -> Result<bool, DecoderInputError> {
    // Use the JVM whitespace set and Unicode case mapping before checking the exact four tokens.
    match kt::lowercase(kt::trim(raw)).as_str() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        _ => Err(DecoderInputError::InvalidBoolean {
            label: label.to_owned(),
            raw: raw.to_owned(),
        }),
    }
}

/// Input failures reach the config loader, which reports them with the command name.
#[derive(Debug, thiserror::Error)]
pub enum DecoderInputError {
    /// The selected file entry could not be read as the requested type.
    #[error("{origin}: {line}: {path} has type {found} rather than {expected}", origin = path_text(origin))]
    WrongType {
        origin: PathBuf,
        line: usize,
        path: String,
        found: String,
        expected: &'static str,
    },
    /// The selected integer does not fit in the JVM int width after truncation.
    #[error("{origin}: {line}: {path} has type out-of-range value {value} rather than 32-bit integer", origin = path_text(origin))]
    IntegerRange {
        origin: PathBuf,
        line: usize,
        path: String,
        value: i64,
    },
    /// Alternative keys for the same numbered-list index require a defined ordering.
    #[error("{path} has multiple keys for list index {index}")]
    AliasedListIndex { path: String, index: i32 },
    /// An environment integer must fit in a signed 64-bit decimal value.
    #[error("{name} must be an integer, got '{raw}'")]
    EnvironmentInteger { name: &'static str, raw: String },
    /// A selected environment size must be positive.
    #[error("{name} must be a positive integer, got '{value}'")]
    NonpositiveSize { name: &'static str, value: i64 },
    /// Boolean inputs use four tokens rather than every boolean spelling the JVM library can coerce.
    #[error("{label} must be one of 1/0/true/false, got '{raw}'")]
    InvalidBoolean { label: String, raw: String },
    /// Path selection retains its argument versus invalid-path diagnostics.
    #[error(transparent)]
    Path(#[from] StatePathsError),
    /// The requested setting has no file key, or state selection has not run.
    #[error("Required value was null.")]
    RequiredValue,
    /// The caller skipped path selection before recording provenance.
    #[error("Key {key} is missing in the map.")]
    MissingPathBase { key: &'static str },
    /// Root ranks need to fit in the provenance format.
    #[error("Root rank is outside the 32-bit integer range.")]
    RootRank,
    /// Provenance refuses to retain a sensitive value.
    #[error(transparent)]
    Record(#[from] ConfigInputRecordError),
}

/// Typed reads against one TOML document or a root's nested table in that document.
#[derive(Debug, Clone, Copy)]
pub struct FileInputs<'a> {
    origin: &'a Path,
    table: &'a TomlTable,
}

impl<'a> FileInputs<'a> {
    /// Starts typed reads at the top of a parsed document.
    pub fn new(tree: &'a TomlTree) -> Self {
        Self {
            origin: tree.origin(),
            table: tree.root(),
        }
    }

    /// Reads a nested table with the same file origin, so relative leaf errors still name that file.
    pub fn in_table(self, table: &'a TomlTable) -> Self {
        Self { table, ..self }
    }

    /// Finds a dotted configuration path. Literal keys should be looked up on their table directly.
    pub fn node(self, path: &str) -> Option<&'a TomlNode> {
        // Presence checks in the JVM server treat a non-object ancestor like an absent leaf.
        // Walk iteratively since a TOML document can contain a deeply nested table.
        let mut table = self.table;
        let mut segments = path.split('.').peekable();
        while let Some(segment) = segments.next() {
            let node = table.get(segment)?;
            if segments.peek().is_none() {
                return Some(node);
            }
            let TomlValue::Table(child) = node.value() else {
                return None;
            };
            table = child;
        }
        None
    }

    /// Checks presence without entering a typed getter. TOML has no explicit null value.
    pub fn has_path(self, path: &str) -> bool {
        self.node(path).is_some()
    }

    /// Reads text, preserving number spellings and the lower-case boolean literals.
    pub fn string(self, path: &str) -> Result<Option<&'a str>, DecoderInputError> {
        self.node(path)
            .map(|node| {
                scalar_text(node.value())
                    .ok_or_else(|| self.wrong_type(node, path, file_type(node.value()), "STRING"))
            })
            .transpose()
    }

    /// Reads a JVM-style integer and refuses values out of range after conversion to a long.
    pub fn int(self, path: &str) -> Result<Option<i32>, DecoderInputError> {
        self.node(path)
            .map(|node| {
                let value = self.number(node, path)?;
                i32::try_from(value).map_err(|_| DecoderInputError::IntegerRange {
                    origin: self.origin.to_owned(),
                    line: node.position().line,
                    path: path.to_owned(),
                    value,
                })
            })
            .transpose()
    }

    /// Reads a JVM-style long, including truncation and saturation from floating-point values.
    pub fn long(self, path: &str) -> Result<Option<i64>, DecoderInputError> {
        self.node(path)
            .map(|node| self.number(node, path))
            .transpose()
    }

    /// Reads an ordered list and applies the text getter's coercion to every member.
    pub fn list(self, path: &str) -> Result<Option<Vec<String>>, DecoderInputError> {
        let Some(node) = self.node(path) else {
            return Ok(None);
        };
        let convert = |member: &'a TomlNode| {
            scalar_text(member.value())
                .map(str::to_owned)
                .ok_or_else(|| {
                    self.wrong_type(
                        member,
                        path,
                        format!("list of {}", file_type(member.value())),
                        "list of STRING",
                    )
                })
        };
        let values: Result<Vec<_>, _> = match node.value() {
            TomlValue::Array(members) => members.iter().map(convert).collect(),
            TomlValue::Table(table) => {
                // The JVM getter also accepts numbered objects, discarding labels and sorting sparse indices.
                let mut members = std::collections::BTreeMap::new();
                for (key, member) in table.iter() {
                    if let Some(index) = kt::to_int_or_null(key).filter(|index| *index >= 0)
                        && members.insert(index, member).is_some()
                    {
                        // Aliases would require reproducing the JVM object's hash iteration order.
                        return Err(DecoderInputError::AliasedListIndex {
                            path: path.to_owned(),
                            index,
                        });
                    }
                }
                if members.is_empty() {
                    return Err(self.wrong_type(node, path, "OBJECT", "LIST"));
                }
                members.into_values().map(convert).collect()
            }
            value => return Err(self.wrong_type(node, path, file_type(value), "LIST")),
        };
        values.map(Some)
    }

    /// Reads the exact boolean tokens after applying the text getter's coercion.
    pub fn bool_strict(self, path: &str, label: &str) -> Result<Option<bool>, DecoderInputError> {
        self.string(path)?
            .map(|raw| parse_boolean(raw, label))
            .transpose()
    }

    fn number(self, node: &TomlNode, path: &str) -> Result<i64, DecoderInputError> {
        let value = node.value();
        let (spelling, quoted) = match value {
            TomlValue::String(raw) => (raw.as_str(), true),
            TomlValue::Integer { spelling, .. } | TomlValue::Float { spelling, .. } => {
                (spelling.as_ref(), false)
            }
            _ => return Err(self.wrong_type(node, path, file_type(value), "NUMBER")),
        };
        classify_number_spelling(spelling, quoted)
            .map_err(|found| self.wrong_type(node, path, found, "NUMBER"))
    }

    fn wrong_type(
        self,
        node: &TomlNode,
        path: &str,
        found: impl Into<String>,
        expected: &'static str,
    ) -> DecoderInputError {
        DecoderInputError::WrongType {
            origin: self.origin.to_owned(),
            line: node.position().line,
            path: path.to_owned(),
            found: found.into(),
            expected,
        }
    }
}

/// Names the JVM-facing type in diagnostics without exposing the value.
pub fn file_type(value: &TomlValue) -> &'static str {
    match value {
        TomlValue::String(_) => "STRING",
        TomlValue::Integer { spelling, .. } | TomlValue::Float { spelling, .. } => {
            classify_number_spelling(spelling, false)
                .err()
                .unwrap_or("NUMBER")
        }
        TomlValue::Boolean(_) => "BOOLEAN",
        TomlValue::Datetime(_) => "DATETIME",
        TomlValue::Array(_) => "LIST",
        TomlValue::Table(_) => "OBJECT",
    }
}

fn scalar_text(value: &TomlValue) -> Option<&str> {
    match value {
        TomlValue::String(text) => Some(text),
        TomlValue::Boolean(true) => Some("true"),
        TomlValue::Boolean(false) => Some("false"),
        _ => value.numeric_spelling(),
    }
}

fn classify_number_spelling(spelling: &str, quoted: bool) -> Result<i64, &'static str> {
    // HOCON reads alternate radix, underscore and special float tokens as text.
    number_from_spelling(spelling, quoted).ok_or("STRING")
}

fn number_from_spelling(spelling: &str, quoted: bool) -> Option<i64> {
    // The JVM tries Long.parseLong before Double.parseDouble. The integer branch accepts
    // BMP decimal digits and does not trim, so large quoted integers can avoid rounding.
    if !quoted && spelling.starts_with('+') {
        return None;
    }
    if let Some(value) = kt::to_long_or_null(spelling) {
        return Some(value);
    }
    let raw = if quoted {
        spelling.trim_matches(|ch| ch <= '\u{20}')
    } else {
        spelling
    };
    let unsigned = raw.strip_prefix(['-', '+']).unwrap_or(raw);
    let negative = raw.starts_with('-');
    let negative_sign = if negative { -1.0 } else { 1.0 };
    let number = match unsigned {
        "NaN" if quoted => f64::NAN,
        "Infinity" if quoted => negative_sign * f64::INFINITY,
        _ => {
            // The JVM permits floating-point suffixes and hexadecimal floats in quoted values.
            let raw = if quoted {
                raw.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(raw)
            } else {
                raw
            };
            let magnitude = raw.strip_prefix(['-', '+']).unwrap_or(raw);
            if let Some(hex) = magnitude
                .strip_prefix("0x")
                .or_else(|| magnitude.strip_prefix("0X"))
                .filter(|_| quoted)
            {
                negative_sign * hex_float(hex)?
            } else {
                // Rust also accepts case-insensitive NaN and inf. Java's decimal grammar does not.
                if !raw
                    .bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
                {
                    return None;
                }
                raw.parse::<f64>().ok()?
            }
        }
    };
    // JVM double-to-long truncates toward zero, saturates on overflow and maps NaN to zero.
    Some(number as i64)
}

fn hex_float(raw: &str) -> Option<f64> {
    let (mantissa, exponent) = raw.split_once(['p', 'P'])?;
    let digits = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // An exponent too large to fit in i64 dominates any mantissa length we can hold.
    let exponent = exponent
        .parse::<i64>()
        .unwrap_or(if exponent.starts_with('-') {
            i64::MIN
        } else {
            i64::MAX
        });
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if integer.is_empty() && fraction.is_empty() {
        return None;
    }

    let mut prefix = 0u64;
    let mut kept = 0;
    let mut omitted = 0i64;
    let mut sticky = false;
    for digit in integer.chars().chain(fraction.chars()) {
        let digit = u64::from(digit.to_digit(16)?);
        if kept == 0 && digit == 0 {
            continue;
        }
        if kept < 16 {
            prefix = (prefix << 4) | digit;
            kept += 1;
        } else {
            omitted += 1;
            sticky |= digit != 0;
        }
    }
    if prefix == 0 {
        return Some(0.0);
    }

    // Round the significand once, ties to even, including bits beyond the retained prefix.
    // Rounding before truncating matters when it carries a value across an integer boundary.
    let shift = (u64::BITS - prefix.leading_zeros()).saturating_sub(f64::MANTISSA_DIGITS);
    if shift != 0 {
        let half = 1 << (shift - 1);
        let tail = prefix & ((1 << shift) - 1);
        prefix >>= shift;
        if tail > half || (tail == half && (sticky || prefix & 1 != 0)) {
            prefix += 1;
        }
    }
    let fraction = i64::try_from(fraction.len()).ok()?;
    let scale = exponent.saturating_add(4 * (omitted - fraction) + i64::from(shift));
    // Magnitudes this small or large already map to zero or an i64 limit, respectively.
    let scale = scale.clamp(-64, 64) as i32;
    Some(prefix as f64 * 2.0_f64.powi(scale))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config_input_catalog::oracle::decoder::{self, Case, Operation, Value, ValueType};
    use crate::{
        RootsConfig, RootsOrigin, ThemeKeyRejection, ThemeRejectionReason, TomlParseError,
    };
    use plainbase_domain::theming::ThemeLeaf;

    const ORACLE_ORIGIN: &str = "plainbase.toml";
    const LOOKUP_INPUTS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config-decoder/lookup-inputs.tsv"
    ));
    const PROVENANCE_INPUTS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config-decoder/input-provenance.toml"
    ));

    fn parse(text: &str) -> Result<TomlTree, TomlParseError> {
        TomlTree::parse(Path::new(ORACLE_ORIGIN), text.as_bytes())
    }

    fn toml_for(case: &Case) -> String {
        let adapt: IndexMap<_, _> = LOOKUP_INPUTS
            .split_terminator('\n')
            .filter(|line| !line.starts_with('#'))
            .map(|line| line.split_once('\t').unwrap())
            .collect();
        assert_eq!(adapt.len(), 9);
        if let Some(text) = adapt.get(case.id) {
            return (*text).to_owned();
        }
        let (hocon, toml) = adapt.last().unwrap();
        case.hocon.replace(hocon, toml)
    }

    fn observe_getter(
        file: FileInputs<'_>,
        case: &Case,
    ) -> Result<Option<Value>, DecoderInputError> {
        let path = case.path;
        Ok(match case.operation {
            Operation::GetString => file
                .string(path)?
                .map(|value| Value::Text(value.to_owned())),
            Operation::GetInt => file.int(path)?.map(Value::Int),
            Operation::GetLong => file.long(path)?.map(Value::Long),
            Operation::GetStringList => file.list(path)?.map(Value::StringList),
            Operation::HasPath => Some(Value::Bool(file.has_path(path))),
            // A present TOML node is never null. Missing values are handled by the caller's presence check.
            Operation::GetIsNull => file.node(path).map(|_| Value::Bool(false)),
            Operation::ValueType => file.node(path).map(|node| {
                Value::Type(match file_type(node.value()) {
                    "STRING" => ValueType::String,
                    "NUMBER" => ValueType::Number,
                    "LIST" => ValueType::List,
                    "OBJECT" => ValueType::Object,
                    "BOOLEAN" => ValueType::Boolean,
                    other => panic!("no JVM value type for {other}"),
                })
            }),
            Operation::Decode => panic!("not a getter"),
        })
    }

    #[test]
    fn typed_getters_match_every_jvm_getter_row() {
        let cases: Vec<_> = decoder::cases()
            .into_iter()
            .filter(|case| case.operation != Operation::Decode)
            .collect();
        assert_eq!(cases.len(), 103);
        for case in cases {
            if case.category == "null" || case.id == "list-null-element" {
                assert!(
                    matches!(parse(&case.hocon), Err(TomlParseError::Syntax { .. })),
                    "{}",
                    case.id
                );
                if case.id == "list-null-element" {
                    assert!(
                        case.expected
                            .unwrap_err()
                            .message
                            .contains("list of NULL rather than list of STRING")
                    );
                    continue;
                }
                let empty = parse("").unwrap();
                let expected = (case.operation == Operation::HasPath).then_some(Value::Bool(false));
                assert_eq!(
                    observe_getter(FileInputs::new(&empty), &case).unwrap(),
                    expected,
                    "{}",
                    case.id
                );
                if case.operation == Operation::GetIsNull {
                    assert_eq!(case.expected, Ok(Value::Bool(true)));
                } else if case.operation == Operation::HasPath {
                    assert_eq!(case.expected, Ok(Value::Bool(false)));
                } else {
                    assert!(case.expected.unwrap_err().class.ends_with("$Null"));
                }
                continue;
            }
            if matches!(case.id, "long-native-overflow" | "long-native-underflow") {
                assert!(
                    matches!(parse(&case.hocon), Err(TomlParseError::Syntax { .. })),
                    "{}",
                    case.id
                );
            }
            let file =
                parse(&toml_for(&case)).unwrap_or_else(|error| panic!("{}: {error}", case.id));
            let actual = observe_getter(FileInputs::new(&file), &case);
            match case.expected {
                Ok(value) => assert_eq!(actual.unwrap(), Some(value), "{}", case.id),
                Err(error) if error.class.ends_with("$Missing") => {
                    assert_eq!(actual.unwrap(), None, "{}", case.id);
                }
                Err(error) if error.class.ends_with("$Parse") => {
                    // TOML accepts the bare leading plus syntactically. The numeric getter still refuses it.
                    assert_eq!(case.id, "int-native-plus");
                    assert!(matches!(
                        actual,
                        Err(DecoderInputError::WrongType {
                            expected: "NUMBER",
                            ..
                        })
                    ));
                }
                Err(error) => {
                    let failure = actual.unwrap_err();
                    assert!(matches!(
                        failure,
                        DecoderInputError::WrongType { .. }
                            | DecoderInputError::IntegerRange { .. }
                    ));
                    assert_eq!(
                        failure.to_string(),
                        error.message.replacen("plainbase.conf", ORACLE_ORIGIN, 1),
                        "{}",
                        case.id
                    );
                }
            }
        }
    }

    #[test]
    fn toml_only_date_and_time_types_are_rejected_by_typed_reads() {
        let corrections = decoder::corrections();
        assert_eq!(corrections.len(), 6);
        let mut checked = 0;
        for correction in corrections {
            match correction.expected {
                "reject-datetime" => {
                    checked += 1;
                    let tree = parse(correction.toml).unwrap();
                    let file = FileInputs::new(&tree);
                    for error in [
                        file.string("value").unwrap_err(),
                        file.int("value").unwrap_err(),
                        file.long("value").unwrap_err(),
                        file.list("value").unwrap_err(),
                        file.bool_strict("value", "value").unwrap_err(),
                    ] {
                        assert!(
                            matches!(error, DecoderInputError::WrongType { found, .. } if found == "DATETIME")
                        );
                    }
                }
                "no-null-literal" => assert!(matches!(
                    parse(correction.toml),
                    Err(TomlParseError::Syntax { .. })
                )),
                // Folder label validation belongs to the root parser.
                _ => assert_eq!(correction.kind, "label-file-order"),
            }
        }
        assert_eq!(checked, 4);
    }

    fn oracle_selection(
        inputs: &mut DecoderInputs<'_>,
        path: &str,
    ) -> Result<Value, DecoderInputError> {
        use Setting::*;
        let early_content = inputs.string(ContentDir)?;
        let insecure = inputs.pick(
            InsecureHttp,
            inputs.bool(InsecureHttp)?,
            |i| i.file_bool(InsecureHttp),
            false,
        )?;
        match path {
            "contentDir" => {
                let raw = inputs.pick(
                    ContentDir,
                    inputs.env(ContentDir),
                    |_| Ok(early_content),
                    "./content",
                )?;
                let path = inputs.path(ContentDir, raw)?;
                Ok(Value::Text(path_text(&path).into_owned()))
            }
            "auth.insecureHttp" => Ok(Value::Bool(insecure)),
            "maxAssetBytes" => inputs
                .positive_size(MaxAssetBytes, PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES)
                .map(Value::Long),
            "host" => inputs
                .pick(
                    Host,
                    inputs.env(Host),
                    |i| i.string(Host),
                    PlainbaseConfig::DEFAULT_HOST,
                )
                .map(|host| Value::Text(host.to_owned())),
            "port" => {
                // Project the port range check here to exercise its integer inputs without assembling config.
                let from_env = inputs.long(Port)?.map(|value| match i32::try_from(value) {
                    Ok(value) => value,
                    Err(_) => {
                        unreachable!("the port width refusal is checked by its scalar selector")
                    }
                });
                inputs
                    .pick(
                        Port,
                        from_env,
                        |i| i.int(Port),
                        PlainbaseConfig::DEFAULT_PORT,
                    )
                    .map(Value::Int)
            }
            "auth.mcpAllowedHosts" => inputs
                .pick(
                    McpAllowedHosts,
                    inputs.env(McpAllowedHosts).map(to_comma_list),
                    |i| i.list(McpAllowedHosts),
                    Vec::new(),
                )
                .map(Value::StringList),
            _ => panic!("unsupported selection {path}"),
        }
    }

    #[test]
    fn input_selection_matches_jvm_shadowing_and_error_precedence() {
        let mut checked = 0;
        for case in decoder::cases()
            .into_iter()
            .filter(|case| case.operation == Operation::Decode)
        {
            if matches!(case.category, "theme" | "labels") {
                continue;
            }
            let mut env = IndexMap::from([("DATA_DIR".to_owned(), "/state".to_owned())]);
            if let Some((name, value)) = &case.env {
                env.insert((*name).to_owned(), value.clone());
            }
            let result = if case.id == "port-null-default" {
                assert!(matches!(
                    parse(&case.hocon),
                    Err(TomlParseError::Syntax { .. })
                ));
                parse("")
            } else {
                parse(&toml_for(&case))
            };
            let file = result.unwrap_or_else(|error| panic!("{}: {error}", case.id));
            let mut inputs = DecoderInputs::new(&env, &file, Path::new("/invocation"));
            if case.id == "env-int-overflow" {
                assert_eq!(
                    inputs.long(Setting::Port).unwrap(),
                    Some(i64::from(i32::MAX) + 1)
                );
                assert_eq!(
                    case.expected.unwrap_err().message,
                    "PLAINBASE_PORT out of range, got '2147483648'"
                );
                continue;
            }
            checked += 1;
            let result = oracle_selection(&mut inputs, case.path);
            match case.expected {
                Ok(value) => assert_eq!(
                    result.unwrap_or_else(|error| panic!("{}: {error}", case.id)),
                    value,
                    "{}",
                    case.id
                ),
                Err(error) => assert_eq!(
                    result.unwrap_err().to_string(),
                    error.message.replacen("plainbase.conf", ORACLE_ORIGIN, 1),
                    "{}",
                    case.id
                ),
            }
        }
        assert_eq!(checked, 32);
    }

    fn record(provenance: &ConfigInputProvenance, setting: Setting) -> &ConfigInputRecord {
        provenance
            .records()
            .iter()
            .find(|record| *record.input() == ConfigInput::Setting(setting))
            .unwrap()
    }

    #[test]
    fn effective_records_keep_selection_path_bases_ignored_presence_and_theme_rejections() {
        use Setting::*;
        let sources = ConfigSources::new(parse(PROVENANCE_INPUTS).unwrap(), parse("").unwrap());
        let env = IndexMap::from_iter(
            [
                ("HOME", "/launch/../home"),
                ("PLAINBASE_HOST", PlainbaseConfig::DEFAULT_HOST),
                ("PLAINBASE_PROXY_SECRET", "proxy-secret-marker"),
                ("PLAINBASE_S3_ACCESS_KEY_ID", "access-key-marker"),
            ]
            .map(|(key, value)| (key.to_owned(), value.to_owned())),
        );
        let mut inputs =
            DecoderInputs::new(&env, &sources.operator, Path::new("/launch/../invocation"));
        let content = inputs
            .pick(
                ContentDir,
                inputs.env(ContentDir),
                |i| i.string(ContentDir),
                "./content",
            )
            .unwrap();
        let content = inputs.path(ContentDir, content).unwrap();
        let data = inputs.state_paths().unwrap();
        let host = inputs
            .pick(
                Host,
                inputs.env(Host),
                |i| i.string(Host),
                PlainbaseConfig::DEFAULT_HOST,
            )
            .unwrap();
        let port = inputs
            .pick(Port, None, |i| i.int(Port), PlainbaseConfig::DEFAULT_PORT)
            .unwrap();
        let mut config = PlainbaseConfig::new(content, data, host.to_owned(), port);
        config.git.enabled = Some(false);
        config.max_write_body_bytes = inputs
            .positive_size(
                MaxWriteBodyBytes,
                PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES,
            )
            .unwrap();
        config.max_asset_bytes = inputs
            .positive_size(MaxAssetBytes, PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES)
            .unwrap();
        config.auth.mcp_allowed_hosts = inputs
            .pick(
                McpAllowedHosts,
                None,
                |i| i.list(McpAllowedHosts),
                Vec::new(),
            )
            .unwrap();
        config.theme.selection.light = ThemeLeaf::of(inputs.string(ThemeLight).unwrap().unwrap());
        config.theme.rejections.push(ThemeKeyRejection {
            key: ThemeDark.file_path().unwrap().to_owned(),
            reason: ThemeRejectionReason::NotAString,
            value_type: Some("LIST".to_owned()),
        });
        for theme in [Theme, ThemeLight, ThemeDark] {
            assert!(inputs.theme_present(theme).unwrap());
        }
        for setting in [
            ProxySecret,
            ProxyIdentityHeader,
            S3Endpoint,
            S3PollSeconds,
            S3AccessKeyId,
            S3SecretAccessKey,
            GitAuthorName,
        ] {
            inputs.record_presence(setting);
        }
        let debug = format!("{inputs:?} {sources:?}");
        assert!(!debug.contains("-marker"));
        let provenance = inputs.provenance(&config, &sources).unwrap();
        assert_eq!(
            provenance.verification(),
            InputVerification::ResolvedUnverifiedExternalDependencies
        );
        assert_eq!(provenance.invocation_cwd(), Path::new("/invocation"));
        assert_eq!(provenance.path_mode(), "implicit_home");
        assert_eq!(provenance.records().len(), 30 + 9);
        let settings = provenance
            .records()
            .iter()
            .filter_map(|record| match record.input() {
                ConfigInput::Setting(setting) => Some(*setting),
                _ => None,
            });
        assert!(settings.eq(Setting::ENTRIES.iter().copied()));
        assert!(
            provenance
                .records()
                .iter()
                .all(|record| record.input().id() != "local.enabled")
        );
        assert_eq!(
            record(&provenance, DataDir).value(),
            &path_value(Path::new("/home/.plainbase"))
        );
        assert_eq!(
            record(&provenance, DataDir).path_base(),
            &InputPathBase::Derived(ConfigInput::Setting(Home))
        );
        assert_eq!(
            record(&provenance, Home).value(),
            &path_value(Path::new("/home"))
        );
        assert_eq!(record(&provenance, Home).source(), InputSource::Environment);
        assert_eq!(
            record(&provenance, ContentDir).value(),
            &path_value(Path::new("/invocation/content"))
        );
        assert_eq!(
            record(&provenance, ContentDir).path_base(),
            &InputPathBase::OriginalCwd
        );
        assert_eq!(record(&provenance, Host).source(), InputSource::Environment);
        assert_eq!(
            record(&provenance, Host).value(),
            &InputValue::Text(PlainbaseConfig::DEFAULT_HOST.to_owned())
        );
        assert_eq!(
            record(&provenance, Port).source(),
            InputSource::OperatorFile
        );
        assert_eq!(
            record(&provenance, Port).value(),
            &InputValue::Integer(i64::from(PlainbaseConfig::DEFAULT_PORT))
        );
        for (setting, size) in [
            (
                MaxWriteBodyBytes,
                PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES,
            ),
            (MaxAssetBytes, PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES),
        ] {
            let size_record = record(&provenance, setting);
            assert_eq!(size_record.source(), InputSource::OperatorFile);
            assert_eq!(size_record.value(), &InputValue::Integer(size));
        }
        assert_eq!(
            record(&provenance, GitAuthorName).ignored_reason(),
            Some(IgnoredInputReason::HistoryDisabled)
        );
        assert_eq!(
            record(&provenance, ProxySecret).ignored_reason(),
            Some(IgnoredInputReason::NonProxyAuth)
        );
        assert_eq!(
            record(&provenance, S3Endpoint).ignored_reason(),
            Some(IgnoredInputReason::LocalStorage)
        );
        let ignored = record(&provenance, S3PollSeconds);
        assert_eq!(
            (ignored.value(), ignored.source()),
            (&InputValue::Presence(true), InputSource::OperatorFile)
        );
        assert_eq!(
            record(&provenance, S3AccessKeyId).value(),
            &InputValue::Presence(true)
        );
        assert_eq!(
            record(&provenance, S3SecretAccessKey).value(),
            &InputValue::Presence(false)
        );
        assert_eq!(record(&provenance, Theme).value(), &InputValue::Absent);
        assert_eq!(
            record(&provenance, ThemeLight).path_base(),
            &InputPathBase::DataDir
        );
        assert_eq!(
            record(&provenance, ThemeLight).value(),
            &InputValue::Text("themes/paper.css".to_owned())
        );
        assert_eq!(
            record(&provenance, ThemeDark).source(),
            InputSource::OperatorFile
        );
        assert_eq!(
            record(&provenance, ThemeDark).value(),
            &InputValue::ThemeRejection {
                reason: ThemeRejectionReason::NotAString,
                value_type: Some("LIST".to_owned()),
            }
        );
        assert_eq!(
            record(&provenance, McpAllowedHosts).value(),
            &InputValue::TextList(config.auth.mcp_allowed_hosts.clone())
        );
        assert_eq!(
            provenance
                .required_environment_names()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            ["HOME", "PLAINBASE_HOST"]
        );
        let root = provenance.records().iter().find(|record| matches!(record.input(), ConfigInput::RootLeaf(leaf) if leaf.root_field == RootField::Path)).unwrap();
        assert_eq!(
            root.path_base(),
            &InputPathBase::Derived(ConfigInput::Setting(ContentDir))
        );
        assert_eq!(root.source(), InputSource::Default);
    }

    #[test]
    fn explicit_state_and_registered_roots_keep_rank_source_and_policy_order() {
        use Setting::*;
        let mut sources = ConfigSources::new(parse("").unwrap(), parse("").unwrap());
        sources.managed_source = InputSource::CandidateRoots;
        sources.verification = InputVerification::EnvironmentOnly;
        let env = IndexMap::from([("DATA_DIR".to_owned(), "legacy/../state".to_owned())]);
        let mut inputs = DecoderInputs::new(&env, &sources.operator, Path::new("/invocation"));
        let data = inputs.state_paths().unwrap();
        let content = inputs.path(ContentDir, "/unused").unwrap();
        let mut config = PlainbaseConfig::new(content, data, "localhost".to_owned(), 8079);
        let mut docs = config.roots.primary().clone();
        docs.history = HistoryMode::Native;
        let mut notes = Root::new(
            RootName::require("notes").unwrap(),
            RootBackend::Local {
                path: "/notes".into(),
            },
            false,
            HistoryMode::Off,
        );
        notes.includes = Some(Vec::new());
        notes.discussions_enabled = false;
        notes
            .folder_labels
            .insert("notes".to_owned(), "Notes".to_owned());
        let globs = to_comma_list(" draft/**, guide/**, draft/** ");
        config.auth.agent_direct_commit_globs.clone_from(&globs);
        let fields = IndexSet::from([RootField::Path, RootField::FolderLabels]);
        inputs
            .root(&notes, &fields, sources.managed_source, InputPathBase::None)
            .unwrap();
        inputs
            .root(
                &docs,
                &fields,
                InputSource::OperatorFile,
                InputPathBase::OriginalCwd,
            )
            .unwrap();
        inputs.policy(&notes.name, &globs, false).unwrap();
        inputs.policy(&docs.name, &globs, true).unwrap();
        config.roots = Arc::new(
            RootsConfig::of(
                vec![docs, notes.clone()],
                RootsOrigin::Explicit,
                true,
                IndexSet::from([notes.name]),
            )
            .unwrap(),
        );
        let provenance = inputs.provenance(&config, &sources).unwrap();
        assert_eq!(
            provenance.verification(),
            InputVerification::EnvironmentOnly
        );
        assert_eq!(provenance.path_mode(), "explicit");
        assert_eq!(
            record(&provenance, DataDir).value(),
            &path_value(Path::new("/invocation/state"))
        );
        assert_eq!(
            record(&provenance, DataDir).path_base(),
            &InputPathBase::OriginalCwd
        );
        assert_eq!(
            record(&provenance, ContentDir).path_base(),
            &InputPathBase::None
        );
        assert_eq!(
            record(&provenance, ContentDir).ignored_reason(),
            Some(IgnoredInputReason::DeclaredPrimary)
        );
        assert_eq!(
            record(&provenance, AgentDirectCommitGlobs).value(),
            &InputValue::TextList(Vec::new())
        );
        assert_eq!(record(&provenance, GitAuthorEmail).ignored_reason(), None);

        let rows = &provenance.records()[Setting::ENTRIES.len() - 1..];
        assert_eq!(rows.len(), 20);
        let (root_leaves, policies) = rows.split_at(18);
        let (leaf_groups, remainder) = root_leaves.as_chunks::<9>();
        assert!(remainder.is_empty());
        for (rank, leaves) in leaf_groups.iter().enumerate() {
            let root = &config.roots.list()[rank];
            let origin = &provenance.roots()[rank];
            assert_eq!(origin.name, root.name);
            assert_eq!(origin.rank, i32::try_from(rank).unwrap());
            let source = if rank == 0 {
                InputSource::OperatorFile
            } else {
                InputSource::CandidateRoots
            };
            assert_eq!(
                (origin.declared_primary, origin.source),
                (rank == 0, source)
            );
            for (record, field) in leaves.iter().zip(RootField::ENTRIES) {
                assert_eq!(
                    *record.input(),
                    ConfigInput::RootLeaf(RootLeaf {
                        root: root.name.clone(),
                        root_field: field
                    })
                );
                assert_eq!(
                    record.source(),
                    if fields.contains(&field) {
                        source
                    } else {
                        InputSource::Default
                    }
                );
            }
        }
        assert_eq!(
            root_leaves[9 + 5].value(),
            &InputValue::TextList(Vec::new())
        );
        assert_eq!(root_leaves[9 + 8].value(), &InputValue::Bool(false));
        assert_eq!(
            policies[0].input().id(),
            "auth.agentDirectCommit.roots.docs"
        );
        assert_eq!(policies[0].source(), InputSource::OperatorFile);
        assert_eq!(policies[0].value(), &InputValue::TextList(globs.clone()));
        assert_eq!(
            policies[1].input().id(),
            "auth.agentDirectCommit.roots.notes"
        );
        assert_eq!(policies[1].source(), InputSource::Default);
        assert_eq!(policies[1].value(), &InputValue::TextList(globs));
    }

    #[test]
    fn literal_table_keys_and_numbered_list_members_follow_their_own_lookup_rules() {
        let tree = parse(PROVENANCE_INPUTS).unwrap();
        let file = FileInputs::new(&tree);
        assert!(file.node("typed.dot.key").is_none());
        assert!(file.node("typed.blocked.leaf").is_none());
        let TomlValue::Table(table) = file.node("typed").unwrap().value() else {
            panic!("missing typed table")
        };
        assert!(
            matches!(table.get("dot.key").unwrap().value(), TomlValue::String(text) if text == "literal")
        );
        assert_eq!(
            file.in_table(table).list("numbered").unwrap().unwrap(),
            ["true", "2024.10"]
        );
    }

    #[test]
    fn object_and_proxy_records_project_only_safe_values() {
        use Setting::*;
        let sources = ConfigSources::new(parse(PROVENANCE_INPUTS).unwrap(), parse("").unwrap());
        let env = IndexMap::from([("DATA_DIR".to_owned(), "/data".to_owned())]);
        let mut inputs = DecoderInputs::new(&env, &sources.operator, Path::new("/invocation"));
        let data = inputs.state_paths().unwrap();
        let content = inputs.path(ContentDir, "./content").unwrap();
        let mut config = PlainbaseConfig::new(content, data, "localhost".to_owned(), 8079);
        config.auth.mode = crate::AuthMode::Proxy;
        config.auth.proxy_secret = Some("private-proxy-token".to_owned());
        config.storage.backend = crate::StorageBackend::Object;
        config.storage.access_key_id = Some("private-access-token".to_owned());
        config.storage.secret_access_key = Some("private-secret-token".to_owned());
        config.storage.endpoint =
            Some("https://example.com/object?key=private-endpoint-token".to_owned());
        config.roots = Arc::new(RootsConfig::synthesized(
            &config.content_dir,
            &config.storage,
        ));
        let provenance = inputs.provenance(&config, &sources).unwrap();
        assert_eq!(
            record(&provenance, S3Endpoint).value(),
            &InputValue::WithheldSensitiveEndpoint(true)
        );
        assert_eq!(
            record(&provenance, ProxySecret).value(),
            &InputValue::Presence(true)
        );
        assert_eq!(
            record(&provenance, S3AccessKeyId).value(),
            &InputValue::Presence(true)
        );
        assert_eq!(
            record(&provenance, S3SecretAccessKey).value(),
            &InputValue::Presence(true)
        );
        assert_eq!(
            record(&provenance, ContentDir).ignored_reason(),
            Some(IgnoredInputReason::ObjectStorage)
        );
        assert_eq!(
            record(&provenance, DataDir).path_base(),
            &InputPathBase::None
        );
        assert!(
            provenance
                .records()
                .iter()
                .all(|record| *record.input() != ConfigInput::Setting(Home))
        );
        assert!(!format!("{provenance:?}").contains("private-"));
        let root = &provenance.records()[Setting::ENTRIES.len()];
        assert_eq!(root.value(), &InputValue::Absent);
        assert_eq!(
            root.path_base(),
            &InputPathBase::Derived(ConfigInput::Setting(StorageBackend))
        );
    }

    #[test]
    fn endpoint_projection_keeps_only_jvm_service_origins() {
        let tree = parse(PROVENANCE_INPUTS).unwrap();
        let file = FileInputs::new(&tree);
        let safe = file.list("typed.endpoints.safe").unwrap().unwrap();
        let withheld = file.list("typed.endpoints.withheld").unwrap().unwrap();
        assert_eq!(safe.len(), 2);
        assert_eq!(withheld.len(), 9);
        for raw in safe {
            assert_eq!(safe_endpoint(&raw), InputValue::ServiceOrigin(raw));
        }
        for raw in withheld {
            assert_eq!(
                safe_endpoint(&raw),
                InputValue::WithheldSensitiveEndpoint(true)
            );
        }
    }
}
