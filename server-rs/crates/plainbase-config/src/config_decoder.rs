//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ConfigDecoder.kt`.

use std::fmt;
use std::path::{Path, PathBuf};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::{
    content::TreePath,
    kt,
    root::{HistoryMode, Root, RootBackend, RootName},
    service::{CommitGlob, CommitGlobError},
    theming::{ThemeLeaf, ThemeSelection},
};

use crate::config_boot_inspector::path_text;
use crate::net::RemoteAddress;
use crate::{
    ConfigInput, ConfigInputCatalog, ConfigInputProvenance, ConfigInputRecord,
    ConfigInputRecordError, ConfigRootProvenance, ConfigSource, ConfigValuePolicy, GitConfig,
    IgnoredInputReason, InputPathBase, InputSource, InputValue, InputVerification,
    MISSING_S3_CREDENTIALS_MESSAGE, PlainbaseConfig, ResolvedStatePaths, RootField, RootLeaf,
    RootPolicy, Setting, StatePathSource, StatePathsError, StorageBackend, StorageBackendError,
    StorageConfig, ThemeConfig, ThemeKeyRejection, ThemeRejectionReason, TomlNode, TomlTable,
    TomlTree, TomlValue, invocation_path, resolve_state_paths,
};

/// The full decode calls this to select the file's themes and retain rejected keys for diagnostics.
pub fn parse_theme(inputs: &mut DecoderInputs<'_>) -> Result<ThemeConfig, DecoderInputError> {
    let mut config = ThemeConfig::default();
    if !inputs.theme_present(Setting::Theme)? {
        return Ok(config);
    }
    // TOML has no explicit null, so a present theme value always has a concrete type.
    let key = file_path(Setting::Theme)?;
    let parent = inputs
        .file()
        .node(key)
        .ok_or(DecoderInputError::RequiredValue)?;
    if !matches!(parent.value(), TomlValue::Table(_)) {
        config.rejections.push(ThemeKeyRejection {
            key: key.to_owned(),
            reason: ThemeRejectionReason::NotABlock,
            value_type: Some(file_type(parent.value()).to_owned()),
        });
        return Ok(config);
    }

    // Diagnostics follow light then dark even when the file declares dark first.
    config.selection = ThemeSelection {
        light: theme_leaf(inputs, Setting::ThemeLight, &mut config.rejections)?,
        dark: theme_leaf(inputs, Setting::ThemeDark, &mut config.rejections)?,
    };
    Ok(config)
}

fn theme_leaf(
    inputs: &mut DecoderInputs<'_>,
    setting: Setting,
    rejections: &mut Vec<ThemeKeyRejection>,
) -> Result<Option<ThemeLeaf>, DecoderInputError> {
    if !inputs.theme_present(setting)? {
        return Ok(None);
    }
    let key = file_path(setting)?;
    let value = inputs
        .file()
        .node(key)
        .ok_or(DecoderInputError::RequiredValue)?
        .value();
    let (reason, value_type) = match value {
        // The JVM server's blank check includes whitespace that Rust's does not.
        TomlValue::String(raw) if kt::is_blank(raw) => (ThemeRejectionReason::Blank, None),
        // Report the reserved override name before general leaf validation rejects it.
        TomlValue::String(raw) if ThemeLeaf::names_override(raw) => {
            (ThemeRejectionReason::OverrideName, None)
        }
        TomlValue::String(raw) => {
            if let Some(leaf) = ThemeLeaf::of(raw) {
                return Ok(Some(leaf));
            }
            (ThemeRejectionReason::NotALeaf, None)
        }
        value => (
            ThemeRejectionReason::NotAString,
            Some(file_type(value).to_owned()),
        ),
    };
    rejections.push(ThemeKeyRejection {
        key: key.to_owned(),
        reason,
        value_type,
    });
    Ok(None)
}

/// The full decode calls this to report the source of the selected content directory.
pub fn content_dir_source(env_value: Option<&str>, file_value: Option<&str>) -> ConfigSource {
    if env_value.is_some() {
        ConfigSource::Env
    } else if file_value.is_some() {
        ConfigSource::File
    } else {
        ConfigSource::Default
    }
}

/// The full decode calls this to assemble Git settings from the resolved enabled flag and author inputs.
pub fn build_git(
    inputs: &mut DecoderInputs<'_>,
    enabled: Option<bool>,
) -> Result<GitConfig, DecoderInputError> {
    use Setting::{GitAuthorEmail, GitAuthorName};

    Ok(GitConfig {
        enabled,
        author_name: inputs
            .pick(
                GitAuthorName,
                inputs.env(GitAuthorName),
                |inputs| inputs.string(GitAuthorName),
                PlainbaseConfig::DEFAULT_GIT_AUTHOR_NAME,
            )?
            .to_owned(),
        author_email: inputs
            .pick(
                GitAuthorEmail,
                inputs.env(GitAuthorEmail),
                |inputs| inputs.string(GitAuthorEmail),
                PlainbaseConfig::DEFAULT_GIT_AUTHOR_EMAIL,
            )?
            .to_owned(),
    })
}

/// The full decode calls this to select storage and refuse invalid object settings at boot.
pub fn build_storage(
    inputs: &mut DecoderInputs<'_>,
    insecure_http: bool,
) -> Result<StorageConfig, DecoderInputError> {
    use Setting::{
        S3AccessKeyId, S3Bucket, S3Endpoint, S3PathStyle, S3PollSeconds, S3Prefix, S3Region,
        S3SecretAccessKey, StorageBackend as Backend,
    };

    let backend = StorageBackend::parse(inputs.pick(
        Backend,
        inputs.env(Backend).map(Some),
        |inputs| inputs.string(Backend).map(|value| value.map(Some)),
        None,
    )?)?;
    if backend == StorageBackend::Local {
        // Local storage reports ignored key names in setting order without decoding their values.
        let ignored_object_keys = [
            S3Endpoint,
            S3Bucket,
            S3Region,
            S3Prefix,
            S3PathStyle,
            S3PollSeconds,
        ]
        .into_iter()
        .filter_map(|setting| match inputs.record_presence(setting) {
            InputSource::Environment => setting.env_name(),
            InputSource::OperatorFile => setting.file_path(),
            _ => None,
        })
        .map(str::to_owned)
        .collect();
        // Credentials contribute only to provenance, outside the list of ignored settings.
        inputs.record_presence(S3AccessKeyId);
        inputs.record_presence(S3SecretAccessKey);
        return Ok(StorageConfig {
            backend,
            ignored_object_keys,
            ..StorageConfig::default()
        });
    }

    let endpoint = inputs
        .pick(
            S3Endpoint,
            inputs.env(S3Endpoint).map(Some),
            |inputs| inputs.string(S3Endpoint).map(|value| value.map(Some)),
            None,
        )?
        .ok_or(DecoderInputError::MissingObjectEndpoint)?;
    if !ConfigValuePolicy::is_absolute_http_url(endpoint) {
        return Err(DecoderInputError::InvalidObjectEndpoint(
            endpoint.to_owned(),
        ));
    }
    if !insecure_http && !ConfigValuePolicy::is_https_url(endpoint) {
        return Err(DecoderInputError::InsecureObjectEndpoint(
            endpoint.to_owned(),
        ));
    }
    // The JVM server's blank predicate governs both the bucket and the credentials.
    let bucket = inputs.pick(
        S3Bucket,
        inputs.env(S3Bucket),
        |inputs| inputs.string(S3Bucket),
        "",
    )?;
    if kt::is_blank(bucket) {
        return Err(DecoderInputError::MissingObjectBucket);
    }
    // Credentials are environment-only. Record their source without entering a file getter.
    let access_key_id = inputs.pick(S3AccessKeyId, inputs.env(S3AccessKeyId), |_| Ok(None), "")?;
    let secret_access_key = inputs.pick(
        S3SecretAccessKey,
        inputs.env(S3SecretAccessKey),
        |_| Ok(None),
        "",
    )?;
    if kt::is_blank(access_key_id) || kt::is_blank(secret_access_key) {
        return Err(DecoderInputError::MissingObjectCredentials);
    }
    let prefix = inputs.pick(
        S3Prefix,
        inputs.env(S3Prefix),
        |inputs| inputs.string(S3Prefix),
        "",
    )?;
    if !prefix.is_empty() {
        require_tree_path_prefix(prefix)?;
    }
    Ok(StorageConfig {
        backend,
        endpoint: Some(endpoint.to_owned()),
        bucket: Some(bucket.to_owned()),
        region: inputs
            .pick(
                S3Region,
                inputs.env(S3Region),
                |inputs| inputs.string(S3Region),
                PlainbaseConfig::DEFAULT_S3_REGION,
            )?
            .to_owned(),
        prefix: prefix.to_owned(),
        path_style: inputs.pick(
            S3PathStyle,
            inputs.bool(S3PathStyle)?,
            |inputs| inputs.file_bool(S3PathStyle),
            true,
        )?,
        poll_seconds: inputs
            .positive_size(S3PollSeconds, PlainbaseConfig::DEFAULT_S3_POLL_SECONDS)?,
        access_key_id: Some(access_key_id.to_owned()),
        secret_access_key: Some(secret_access_key.to_owned()),
        ignored_object_keys: Vec::new(),
    })
}

/// The full decode calls this through storage selection to validate a nonempty object key prefix.
pub fn require_tree_path_prefix(prefix: &str) -> Result<(), DecoderInputError> {
    // TreePath validates the shape. Object keys still use the operator's original spelling.
    TreePath::of(prefix)
        .map(|_| ())
        .ok_or_else(|| DecoderInputError::InvalidObjectPrefix(prefix.to_owned()))
}

/// The full decode calls this to reject the first invalid trusted-proxy CIDR without resolving hostnames.
pub fn require_parseable_cidrs(cidrs: Vec<String>) -> Result<Vec<String>, DecoderInputError> {
    if let Some(cidr) = cidrs
        .iter()
        .find(|cidr| !RemoteAddress::is_parseable_cidr(cidr))
    {
        return Err(DecoderInputError::InvalidTrustedProxyCidr(cidr.to_owned()));
    }
    Ok(cidrs)
}

/// The full decode calls this to validate globs in input order before they can authorize any writes.
pub fn require_parseable_globs(globs: Vec<String>) -> Result<Vec<String>, DecoderInputError> {
    for glob in &globs {
        // Parsing only checks the grammar here. The declaring root is attached when building its policy.
        CommitGlob::parse(glob, RootName::PRIMARY)?;
    }
    Ok(globs)
}

/// The full decode calls this to narrow the environment port without wrapping out-of-range input.
pub fn to_int_in_range(value: i64, key: &str) -> Result<i32, DecoderInputError> {
    i32::try_from(value).map_err(|_| DecoderInputError::IntOutOfRange {
        key: key.to_owned(),
        value,
    })
}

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

    /// Reads the selected TOML string.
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

    /// Reads the selected TOML boolean.
    pub fn file_bool(&self, setting: Setting) -> Result<Option<bool>, DecoderInputError> {
        self.file.bool_strict(file_path(setting)?)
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
                raw.parse()
                    .map_err(|_| DecoderInputError::EnvironmentInteger {
                        name,
                        raw: raw.to_owned(),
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
    /// The selected integer does not fit in a signed 32-bit value.
    #[error("{origin}: {line}: {path} has type out-of-range value {value} rather than 32-bit integer", origin = path_text(origin))]
    IntegerRange {
        origin: PathBuf,
        line: usize,
        path: String,
        value: i64,
    },
    /// An environment integer must fit in a signed 64-bit decimal value.
    #[error("{name} must be an integer, got '{raw}'")]
    EnvironmentInteger { name: &'static str, raw: String },
    /// A selected environment size must be positive.
    #[error("{name} must be a positive integer, got '{value}'")]
    NonpositiveSize { name: &'static str, value: i64 },
    /// An environment boolean must use one of the four supported tokens.
    #[error("{label} must be one of 1/0/true/false, got '{raw}'")]
    InvalidBoolean { label: String, raw: String },
    /// The selected storage backend name is unknown.
    #[error(transparent)]
    StorageBackend(#[from] StorageBackendError),
    /// Object storage requires an endpoint.
    #[error(
        "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)"
    )]
    MissingObjectEndpoint,
    /// The endpoint must be an absolute HTTP(S) URL.
    #[error("storage.object.endpoint is not an absolute http(s) URL: '{0}'")]
    InvalidObjectEndpoint(String),
    /// Sending credentials over plaintext requires the explicit insecure HTTP setting.
    #[error(
        "storage.object.endpoint must be https to protect S3 credentials in transit: '{0}' (set PLAINBASE_INSECURE_HTTP=1 to knowingly send credentials over plaintext)"
    )]
    InsecureObjectEndpoint(String),
    /// Object storage requires a nonblank bucket.
    #[error("storage.object.bucket is required when storage.backend=object")]
    MissingObjectBucket,
    /// Both environment credentials must be present and nonblank.
    #[error("{MISSING_S3_CREDENTIALS_MESSAGE}")]
    MissingObjectCredentials,
    /// A nonempty object prefix must be a valid content-relative path.
    #[error(
        "storage.object.prefix is not a valid key prefix: '{0}' (a relative /-joined path, no . or .. segments)"
    )]
    InvalidObjectPrefix(String),
    /// Trusted proxy entries must be numeric IPv4 or IPv6 networks.
    #[error(
        "PLAINBASE_TRUSTED_PROXY contains an unparseable CIDR: '{0}' (expected a.b.c.d/n or IPv6/n)"
    )]
    InvalidTrustedProxyCidr(String),
    /// A declared direct-commit glob is malformed.
    #[error(transparent)]
    CommitGlob(#[from] CommitGlobError),
    /// The selected environment value does not fit in a signed 32-bit integer.
    #[error("{key} out of range, got '{value}'")]
    IntOutOfRange { key: String, value: i64 },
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

    /// Reads a TOML string.
    pub fn string(self, path: &str) -> Result<Option<&'a str>, DecoderInputError> {
        self.node(path)
            .map(|node| match node.value() {
                TomlValue::String(value) => Ok(value.as_str()),
                value => Err(self.wrong_type(node, path, file_type(value), "STRING")),
            })
            .transpose()
    }

    /// Reads a TOML integer within the signed 32-bit range.
    pub fn int(self, path: &str) -> Result<Option<i32>, DecoderInputError> {
        self.node(path)
            .map(|node| {
                let value = self.integer(node, path)?;
                i32::try_from(value).map_err(|_| DecoderInputError::IntegerRange {
                    origin: self.origin.to_owned(),
                    line: node.position().line,
                    path: path.to_owned(),
                    value,
                })
            })
            .transpose()
    }

    /// Reads a signed 64-bit TOML integer.
    pub fn long(self, path: &str) -> Result<Option<i64>, DecoderInputError> {
        self.node(path)
            .map(|node| self.integer(node, path))
            .transpose()
    }

    /// Reads a TOML array of strings in document order.
    pub fn list(self, path: &str) -> Result<Option<Vec<String>>, DecoderInputError> {
        let Some(node) = self.node(path) else {
            return Ok(None);
        };
        let members = match node.value() {
            TomlValue::Array(members) => members,
            value => return Err(self.wrong_type(node, path, file_type(value), "LIST")),
        };
        members
            .iter()
            .map(|member| match member.value() {
                TomlValue::String(value) => Ok(value.clone()),
                value => Err(self.wrong_type(
                    member,
                    path,
                    format!("list of {}", file_type(value)),
                    "list of STRING",
                )),
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// Reads a TOML boolean.
    pub fn bool_strict(self, path: &str) -> Result<Option<bool>, DecoderInputError> {
        self.node(path)
            .map(|node| match node.value() {
                TomlValue::Boolean(value) => Ok(*value),
                value => Err(self.wrong_type(node, path, file_type(value), "BOOLEAN")),
            })
            .transpose()
    }

    fn integer(self, node: &TomlNode, path: &str) -> Result<i64, DecoderInputError> {
        match node.value() {
            TomlValue::Integer { value, .. } => Ok(*value),
            value => Err(self.wrong_type(node, path, file_type(value), "INTEGER")),
        }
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

/// Names the parsed TOML type in diagnostics without exposing the value.
pub fn file_type(value: &TomlValue) -> &'static str {
    match value {
        TomlValue::String(_) => "STRING",
        TomlValue::Integer { .. } => "INTEGER",
        TomlValue::Float { .. } => "FLOAT",
        TomlValue::Boolean(_) => "BOOLEAN",
        TomlValue::Datetime(_) => "DATETIME",
        TomlValue::Array(_) => "LIST",
        TomlValue::Table(_) => "OBJECT",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config_input_catalog::oracle::decoder::{self, Case, Operation, Value};
    use crate::{RootsConfig, RootsOrigin, TomlParseError};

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

    fn decode_theme(toml: &str) -> ThemeConfig {
        let tree = parse(toml).unwrap();
        let env = IndexMap::new();
        let mut inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
        parse_theme(&mut inputs).unwrap()
    }

    #[test]
    fn theme_requires_a_table_and_toml_has_no_explicit_null() {
        assert_eq!(decode_theme(""), ThemeConfig::default());
        let config = decode_theme("theme = 12");
        assert_eq!(config.selection, ThemeSelection::BUNDLED);
        assert_eq!(
            config.rejections,
            [ThemeKeyRejection {
                key: "theme".to_owned(),
                reason: ThemeRejectionReason::NotABlock,
                value_type: Some("INTEGER".to_owned()),
            }]
        );
        assert!(matches!(
            parse("theme = null"),
            Err(TomlParseError::Syntax { .. })
        ));
        assert!(matches!(
            parse("theme.light = null"),
            Err(TomlParseError::Syntax { .. })
        ));
    }

    #[test]
    fn theme_leaves_report_plain_toml_types_in_light_then_dark_order() {
        let config = decode_theme("theme.dark = 1.25\ntheme.light = 12");
        assert_eq!(config.selection, ThemeSelection::BUNDLED);
        assert_eq!(config.rejections.len(), 2);
        let light = &config.rejections[0];
        assert_eq!(light.key, "theme.light");
        assert_eq!(light.reason, ThemeRejectionReason::NotAString);
        assert_eq!(light.value_type.as_deref(), Some("INTEGER"));
        let dark = &config.rejections[1];
        assert_eq!(dark.key, "theme.dark");
        assert_eq!(dark.reason, ThemeRejectionReason::NotAString);
        assert_eq!(dark.value_type.as_deref(), Some("FLOAT"));
    }

    #[test]
    fn theme_checks_blank_and_override_before_general_leaf_validation() {
        let config = decode_theme(
            r#"theme.dark = "themes/Cuſtom.css"
theme.light = "\u001c\u00a0""#,
        );
        assert_eq!(config.selection, ThemeSelection::BUNDLED);
        assert_eq!(config.rejections.len(), 2);
        let light = &config.rejections[0];
        assert_eq!(light.key, "theme.light");
        assert_eq!(light.reason, ThemeRejectionReason::Blank);
        assert_eq!(light.value_type, None);
        let dark = &config.rejections[1];
        assert_eq!(dark.key, "theme.dark");
        assert_eq!(dark.reason, ThemeRejectionReason::OverrideName);
        assert_eq!(dark.value_type, None);
    }

    #[test]
    fn theme_keeps_a_valid_leaf_alongside_a_rejected_leaf() {
        let config = decode_theme(
            r#"theme.light = " paper.css "
theme.dark = "themes/night.yml""#,
        );
        assert_eq!(config.selection.light, None);
        assert_eq!(
            config.selection.dark.as_ref().map(ThemeLeaf::value),
            Some("themes/night.yml")
        );
        assert_eq!(
            config.rejections,
            [ThemeKeyRejection {
                key: "theme.light".to_owned(),
                reason: ThemeRejectionReason::NotALeaf,
                value_type: None,
            }]
        );
    }

    #[test]
    fn theme_selection_matches_jvm_oracle() {
        use decoder::ValueType;

        let cases: Vec<_> = decoder::cases()
            .into_iter()
            .filter(|case| case.category == "theme")
            .collect();
        assert_eq!(cases.len(), 10);
        for case in cases {
            let id = case.id;
            assert_eq!(case.operation, Operation::Decode, "{id}");
            let Ok(Value::Theme {
                light,
                dark,
                mut rejections,
            }) = case.expected
            else {
                panic!("{id}: expected a JVM theme result");
            };

            let toml = match case.hocon.as_str() {
                "theme = [paper.css]" => "theme = ['paper.css']",
                "theme { light = paper.css, dark = themes/tinted.yml }" => {
                    "theme = { light = 'paper.css', dark = 'themes/tinted.yml' }"
                }
                r#"theme { dark = themes/CuStOm.css, light = "\u001c\u00a0" }"# => {
                    r#"theme = { dark = 'themes/CuStOm.css', light = "\u001c\u00a0" }"#
                }
                r#"theme { light = ../paper.css, dark = " paper.css " }"# => {
                    r#"theme = { light = '../paper.css', dark = " paper.css " }"#
                }
                "theme { light = custom.css, dark = {} }" => {
                    "theme = { light = 'custom.css', dark = {} }"
                }
                r#"theme { light = style.CSS, dark = "style.css\n" }"# => {
                    r#"theme = { light = 'style.CSS', dark = "style.css\n" }"#
                }
                hocon => hocon,
            };
            let mut toml = toml.replacen("theme {", "theme = {", 1);
            if let Some(null) = rejections
                .iter()
                .find(|rejection| rejection.reason == ThemeRejectionReason::Null)
            {
                assert!(
                    matches!(parse(&toml), Err(TomlParseError::Syntax { .. })),
                    "{id}: explicit null must fail TOML parsing"
                );
                if null.path == "theme" {
                    continue;
                }
                assert_eq!(null.path, "theme.light", "{id}");
                // Omit the null leaf after checking the refusal so the numeric sibling is checked too.
                toml = toml.replacen("light = null, ", "", 1);
                rejections.retain(|rejection| rejection.reason != ThemeRejectionReason::Null);
            }

            let tree = parse(&toml).unwrap_or_else(|error| panic!("{id}: {error}"));
            let env = IndexMap::new();
            let mut inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
            let config = parse_theme(&mut inputs).unwrap_or_else(|error| panic!("{id}: {error}"));
            assert_eq!(
                (
                    config.selection.light.as_ref().map(ThemeLeaf::value),
                    config.selection.dark.as_ref().map(ThemeLeaf::value),
                ),
                (light.as_deref(), dark.as_deref()),
                "{id}"
            );
            let expected: Vec<_> = rejections
                .into_iter()
                .map(|rejection| ThemeKeyRejection {
                    key: rejection.path,
                    reason: rejection.reason,
                    value_type: rejection.value_type.map(|value_type| {
                        match value_type {
                            ValueType::Boolean => "BOOLEAN",
                            ValueType::List => "LIST",
                            // The JVM calls 2024.10 NUMBER. TOML parses it as a float.
                            ValueType::Number => "FLOAT",
                            ValueType::Object => "OBJECT",
                            ValueType::String => "STRING",
                            ValueType::Null => panic!("{id}: null must fail TOML parsing"),
                        }
                        .to_owned()
                    }),
                })
                .collect();
            assert_eq!(config.rejections, expected, "{id}");
        }
    }

    #[test]
    fn content_directory_source_uses_presence_and_environment_precedence() {
        assert_eq!(
            content_dir_source(Some(""), Some("file")),
            ConfigSource::Env
        );
        assert_eq!(content_dir_source(None, Some("")), ConfigSource::File);
        assert_eq!(content_dir_source(None, None), ConfigSource::Default);
    }

    #[test]
    fn git_selects_environment_then_file_and_preserves_enabled() {
        let tree = parse("git.authorName = []\ngit.authorEmail = 'file@example.test'").unwrap();
        let env = IndexMap::from([("PLAINBASE_GIT_AUTHOR_NAME".to_owned(), String::new())]);
        let mut inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
        let git = build_git(&mut inputs, Some(false)).unwrap();
        assert_eq!(git.enabled, Some(false));
        assert_eq!(git.author_name, "");
        assert_eq!(git.author_email, "file@example.test");
        assert_eq!(
            inputs.selected[&Setting::GitAuthorName],
            InputSource::Environment
        );
        assert_eq!(
            inputs.selected[&Setting::GitAuthorEmail],
            InputSource::OperatorFile
        );
    }

    #[test]
    fn git_defaults_keep_automatic_detection_and_default_author() {
        let tree = parse("").unwrap();
        let env = IndexMap::new();
        let mut inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
        assert_eq!(build_git(&mut inputs, None).unwrap(), GitConfig::default());
    }

    #[test]
    fn local_storage_reports_ignored_keys_in_order_and_only_records_credential_presence() {
        let tree = parse(
            "storage.object.pollSeconds = '30'\nstorage.object.bucket = []\nstorage.object.endpoint = []",
        )
        .unwrap();
        let env = IndexMap::from([
            ("PLAINBASE_S3_ENDPOINT".to_owned(), "not a URL".to_owned()),
            (
                "PLAINBASE_S3_PATH_STYLE".to_owned(),
                "not a boolean".to_owned(),
            ),
            (
                "PLAINBASE_S3_ACCESS_KEY_ID".to_owned(),
                "access-marker".to_owned(),
            ),
            (
                "PLAINBASE_S3_SECRET_ACCESS_KEY".to_owned(),
                "secret-marker".to_owned(),
            ),
        ]);
        let mut inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
        let storage = build_storage(&mut inputs, false).unwrap();
        assert_eq!(
            storage,
            StorageConfig {
                ignored_object_keys: vec![
                    "PLAINBASE_S3_ENDPOINT".to_owned(),
                    "storage.object.bucket".to_owned(),
                    "PLAINBASE_S3_PATH_STYLE".to_owned(),
                    "storage.object.pollSeconds".to_owned(),
                ],
                ..StorageConfig::default()
            }
        );
        assert_eq!(
            inputs.selected[&Setting::S3Endpoint],
            InputSource::Environment
        );
        assert_eq!(
            inputs.selected[&Setting::S3PollSeconds],
            InputSource::OperatorFile
        );
        assert_eq!(inputs.selected[&Setting::S3Region], InputSource::Default);
        assert_eq!(
            inputs.selected[&Setting::S3AccessKeyId],
            InputSource::Environment
        );
        assert_eq!(
            inputs.selected[&Setting::S3SecretAccessKey],
            InputSource::Environment
        );
    }

    fn object_environment() -> IndexMap<String, String> {
        IndexMap::from([
            ("PLAINBASE_STORAGE_BACKEND".to_owned(), "object".to_owned()),
            (
                "PLAINBASE_S3_ENDPOINT".to_owned(),
                "https://objects.example.test".to_owned(),
            ),
            ("PLAINBASE_S3_BUCKET".to_owned(), "docs".to_owned()),
            (
                "PLAINBASE_S3_ACCESS_KEY_ID".to_owned(),
                "access-marker".to_owned(),
            ),
            (
                "PLAINBASE_S3_SECRET_ACCESS_KEY".to_owned(),
                "secret-marker".to_owned(),
            ),
        ])
    }

    fn decode_storage(
        toml: &str,
        env: &IndexMap<String, String>,
        insecure_http: bool,
    ) -> Result<StorageConfig, DecoderInputError> {
        let tree = parse(toml).unwrap();
        let mut inputs = DecoderInputs::new(env, &tree, Path::new("/invocation"));
        build_storage(&mut inputs, insecure_http)
    }

    #[test]
    fn object_storage_selects_region_from_environment_then_file() {
        let mut env = object_environment();
        env.insert("PLAINBASE_S3_REGION".to_owned(), "env-region".to_owned());
        let file = "storage.object.region = 'file-region'";
        assert_eq!(
            decode_storage("", &env, false).unwrap().region,
            "env-region"
        );
        assert_eq!(
            decode_storage(file, &env, false).unwrap().region,
            "env-region"
        );
        env.shift_remove("PLAINBASE_S3_REGION");
        assert_eq!(
            decode_storage(file, &env, false).unwrap().region,
            "file-region"
        );
    }

    #[test]
    fn object_storage_prefers_environment_endpoint() {
        let env = object_environment();
        let file = "storage.object.endpoint = 'https://file-objects.example.test'";
        let storage = decode_storage(file, &env, false).unwrap();
        assert_eq!(
            storage.endpoint.as_deref(),
            Some("https://objects.example.test")
        );
    }

    #[test]
    fn object_storage_prefers_environment_prefix() {
        let mut env = object_environment();
        env.insert("PLAINBASE_S3_PREFIX".to_owned(), "env/docs".to_owned());
        let file = "storage.object.prefix = 'file/docs'";
        assert_eq!(
            decode_storage(file, &env, false).unwrap().prefix,
            "env/docs"
        );
    }

    #[test]
    fn object_storage_checks_absolute_endpoint_before_https() {
        let mut env = object_environment();
        env.insert(
            "PLAINBASE_S3_ENDPOINT".to_owned(),
            "objects/path".to_owned(),
        );
        let error = decode_storage("", &env, false).unwrap_err();
        assert_eq!(
            error.to_string(),
            "storage.object.endpoint is not an absolute http(s) URL: 'objects/path'"
        );
    }

    #[test]
    fn object_storage_reports_missing_endpoint_before_missing_bucket() {
        let mut env = object_environment();
        env.shift_remove("PLAINBASE_S3_ENDPOINT");
        env.shift_remove("PLAINBASE_S3_BUCKET");
        let error = decode_storage("", &env, false).unwrap_err();
        assert_eq!(
            error.to_string(),
            "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)"
        );
    }

    #[test]
    fn object_storage_rejects_jvm_blank_credentials() {
        for name in [
            "PLAINBASE_S3_ACCESS_KEY_ID",
            "PLAINBASE_S3_SECRET_ACCESS_KEY",
        ] {
            let mut env = object_environment();
            env.insert(name.to_owned(), "\u{001c}".to_owned());
            let error = decode_storage("", &env, false).expect_err(name);
            assert!(matches!(error, DecoderInputError::MissingObjectCredentials));
            assert_eq!(error.to_string(), MISSING_S3_CREDENTIALS_MESSAGE, "{name}");
        }
    }

    #[test]
    fn storage_rejects_a_quoted_poll_seconds() {
        let result = decode_storage(
            r#"storage.object.pollSeconds = "30""#,
            &object_environment(),
            false,
        );
        assert_wrong_file_type(
            result,
            "plainbase.toml: 1: storage.object.pollSeconds has type STRING rather than INTEGER",
        );
    }

    #[test]
    fn storage_prefers_the_environment_refusal_when_both_path_style_values_are_invalid() {
        let mut env = object_environment();
        env.insert("PLAINBASE_S3_PATH_STYLE".to_owned(), "maybe".to_owned());
        let file = "storage.object.pathStyle = []";
        let error = decode_storage(file, &env, false).unwrap_err();
        assert!(matches!(error, DecoderInputError::InvalidBoolean { .. }));
        assert_eq!(
            error.to_string(),
            "PLAINBASE_S3_PATH_STYLE must be one of 1/0/true/false, got 'maybe'"
        );
        env.insert("PLAINBASE_S3_PATH_STYLE".to_owned(), "false".to_owned());
        assert!(!decode_storage(file, &env, false).unwrap().path_style);
        env.shift_remove("PLAINBASE_S3_PATH_STYLE");
        assert_wrong_file_type(
            decode_storage(file, &env, false),
            "plainbase.toml: 1: storage.object.pathStyle has type LIST rather than BOOLEAN",
        );
    }

    #[test]
    fn storage_prefers_the_environment_refusal_when_both_poll_values_are_invalid() {
        let mut env = object_environment();
        env.insert("PLAINBASE_S3_POLL_SECONDS".to_owned(), "bogus".to_owned());
        let file = "storage.object.pollSeconds = '30'";
        let error = decode_storage(file, &env, false).unwrap_err();
        assert!(matches!(
            error,
            DecoderInputError::EnvironmentInteger { .. }
        ));
        assert_eq!(
            error.to_string(),
            "PLAINBASE_S3_POLL_SECONDS must be an integer, got 'bogus'"
        );
        env.insert("PLAINBASE_S3_POLL_SECONDS".to_owned(), "0".to_owned());
        let error = decode_storage(file, &env, false).unwrap_err();
        assert!(matches!(error, DecoderInputError::NonpositiveSize { .. }));
        assert_eq!(
            error.to_string(),
            "PLAINBASE_S3_POLL_SECONDS must be a positive integer, got '0'"
        );
        env.insert("PLAINBASE_S3_POLL_SECONDS".to_owned(), "30".to_owned());
        assert_eq!(decode_storage(file, &env, false).unwrap().poll_seconds, 30);
    }

    #[test]
    fn storage_refuses_unknown_backend_with_its_original_message() {
        let error =
            decode_storage("storage.backend = 'archive'", &IndexMap::new(), false).unwrap_err();
        assert!(matches!(error, DecoderInputError::StorageBackend(_)));
        assert_eq!(
            error.to_string(),
            "Unknown storage.backend 'archive' - legal values: local, object"
        );
    }

    #[test]
    fn object_storage_requires_an_absolute_endpoint_and_explicit_plaintext_consent() {
        let mut env = object_environment();
        env.shift_remove("PLAINBASE_S3_ENDPOINT");
        let error = decode_storage("", &env, false).unwrap_err();
        assert!(matches!(error, DecoderInputError::MissingObjectEndpoint));
        assert_eq!(
            error.to_string(),
            "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)"
        );
        let error =
            decode_storage("storage.object.endpoint = 'objects/path'", &env, true).unwrap_err();
        assert!(matches!(error, DecoderInputError::InvalidObjectEndpoint(_)));
        assert_eq!(
            error.to_string(),
            "storage.object.endpoint is not an absolute http(s) URL: 'objects/path'"
        );
        let file = "storage.object.endpoint = 'http://objects.example.test'";
        let error = decode_storage(file, &env, false).unwrap_err();
        assert!(matches!(
            error,
            DecoderInputError::InsecureObjectEndpoint(_)
        ));
        assert_eq!(
            error.to_string(),
            concat!(
                "storage.object.endpoint must be https to protect S3 credentials in transit: 'http://objects.example.test' ",
                "(set PLAINBASE_INSECURE_HTTP=1 to knowingly send credentials over plaintext)"
            )
        );
        assert_eq!(
            decode_storage(file, &env, true)
                .unwrap()
                .endpoint
                .as_deref(),
            Some("http://objects.example.test")
        );
    }

    #[test]
    fn object_storage_requires_a_nonblank_bucket_and_environment_credentials() {
        let mut env = object_environment();
        env.insert("PLAINBASE_S3_BUCKET".to_owned(), "\u{001c}".to_owned());
        env.shift_remove("PLAINBASE_S3_ACCESS_KEY_ID");
        let file = r#"
storage.object.bucket = "file-bucket"
storage.object.accessKeyId = "file-access-marker"
storage.object.secretAccessKey = "file-secret-marker"
storage.object.prefix = "../invalid"
"#;
        let error = decode_storage(file, &env, false).unwrap_err();
        assert!(matches!(error, DecoderInputError::MissingObjectBucket));
        assert_eq!(
            error.to_string(),
            "storage.object.bucket is required when storage.backend=object"
        );
        env.shift_remove("PLAINBASE_S3_BUCKET");
        let error = decode_storage(file, &env, false).unwrap_err();
        assert!(matches!(error, DecoderInputError::MissingObjectCredentials));
        assert_eq!(error.to_string(), MISSING_S3_CREDENTIALS_MESSAGE);
        assert!(!format!("{error:?} {error}").contains("-marker"));

        env.insert(
            "PLAINBASE_S3_ACCESS_KEY_ID".to_owned(),
            "access-marker".to_owned(),
        );
        env.insert(
            "PLAINBASE_S3_SECRET_ACCESS_KEY".to_owned(),
            "\u{00a0}".to_owned(),
        );
        let error = decode_storage(file, &env, false).unwrap_err();
        assert!(matches!(error, DecoderInputError::MissingObjectCredentials));
        assert_eq!(error.to_string(), MISSING_S3_CREDENTIALS_MESSAGE);
    }

    #[test]
    fn object_storage_validates_prefix_without_normalizing_its_spelling() {
        let env = object_environment();
        let error = decode_storage(
            "storage.object.prefix = 'docs/../pages'\nstorage.object.region = []",
            &env,
            false,
        )
        .unwrap_err();
        assert!(matches!(error, DecoderInputError::InvalidObjectPrefix(_)));
        assert_eq!(
            error.to_string(),
            "storage.object.prefix is not a valid key prefix: 'docs/../pages' (a relative /-joined path, no . or .. segments)"
        );
        let storage =
            decode_storage("storage.object.prefix = 'cafe\u{0301}/pages'", &env, false).unwrap();
        assert_eq!(storage.prefix, "cafe\u{0301}/pages");
        assert_eq!(storage.region, PlainbaseConfig::DEFAULT_S3_REGION);
        assert_eq!(
            storage.poll_seconds,
            PlainbaseConfig::DEFAULT_S3_POLL_SECONDS
        );
        assert!(storage.path_style);
        assert_eq!(storage.access_key_id.as_deref(), Some("access-marker"));
        assert_eq!(storage.secret_access_key.as_deref(), Some("secret-marker"));
        assert!(!format!("{storage:?}").contains("-marker"));
        assert_eq!(decode_storage("", &env, false).unwrap().prefix, "");
    }

    #[test]
    fn cidr_validation_preserves_order_and_reports_the_first_bad_literal() {
        let cidrs = vec!["::1/128".to_owned(), "127.0.0.0/8".to_owned()];
        assert_eq!(require_parseable_cidrs(cidrs.clone()).unwrap(), cidrs);
        let mut invalid = cidrs;
        invalid.push("localhost/8".to_owned());
        invalid.push("127.0.0.0/99".to_owned());
        let error = require_parseable_cidrs(invalid).unwrap_err();
        assert!(matches!(
            error,
            DecoderInputError::InvalidTrustedProxyCidr(_)
        ));
        assert_eq!(
            error.to_string(),
            "PLAINBASE_TRUSTED_PROXY contains an unparseable CIDR: 'localhost/8' (expected a.b.c.d/n or IPv6/n)"
        );
    }

    #[test]
    fn glob_validation_returns_original_patterns_and_first_domain_refusal() {
        let globs = vec!["/pages/**/".to_owned(), "cafe\u{0301}/*".to_owned()];
        assert_eq!(require_parseable_globs(globs.clone()).unwrap(), globs);
        let mut invalid = globs;
        invalid.push("pages/../*".to_owned());
        invalid.push("".to_owned());
        let error = require_parseable_globs(invalid).unwrap_err();
        assert!(matches!(
            error,
            DecoderInputError::CommitGlob(CommitGlobError::DotSegment(_))
        ));
        assert_eq!(
            error.to_string(),
            "agentDirectCommit glob must not contain a '.' or '..' segment: 'pages/../*'"
        );
    }

    #[test]
    fn environment_port_narrows_only_inside_signed_32_bit_range() {
        assert_eq!(
            to_int_in_range(i64::from(i32::MIN), "PLAINBASE_PORT").unwrap(),
            i32::MIN
        );
        assert_eq!(
            to_int_in_range(i64::from(i32::MAX), "PLAINBASE_PORT").unwrap(),
            i32::MAX
        );
        let error = to_int_in_range(2_147_483_648, "PLAINBASE_PORT").unwrap_err();
        assert!(matches!(error, DecoderInputError::IntOutOfRange { .. }));
        assert_eq!(
            error.to_string(),
            "PLAINBASE_PORT out of range, got '2147483648'"
        );
        let error = to_int_in_range(-2_147_483_649, "PLAINBASE_PORT").unwrap_err();
        assert!(matches!(error, DecoderInputError::IntOutOfRange { .. }));
        assert_eq!(
            error.to_string(),
            "PLAINBASE_PORT out of range, got '-2147483649'"
        );
    }

    #[test]
    fn quoted_file_integer_is_refused() -> Result<(), TomlParseError> {
        let tree = parse(r#"port = "8080""#)?;
        let env = IndexMap::new();
        let inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
        let result = inputs.int(Setting::Port);
        assert!(
            matches!(result, Err(DecoderInputError::WrongType { .. })),
            "{result:?}"
        );
        assert_eq!(
            result.map_err(|error| error.to_string()),
            Err("plainbase.toml: 1: port has type STRING rather than INTEGER".to_owned())
        );
        Ok(())
    }

    #[test]
    fn quoted_file_wide_integer_is_refused_as_port() -> Result<(), TomlParseError> {
        let tree = parse(r#"port = "4294967296""#)?;
        let env = IndexMap::new();
        let inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
        assert_eq!(
            inputs.int(Setting::Port).map_err(|error| error.to_string()),
            Err("plainbase.toml: 1: port has type STRING rather than INTEGER".to_owned())
        );
        Ok(())
    }

    #[test]
    fn quoted_file_integers_are_refused_as_asset_sizes() {
        let env = IndexMap::new();
        let results = ["8080", "4294967296"].map(|value| {
            let tree = parse(&format!(r#"maxAssetBytes = "{value}""#)).unwrap();
            let mut inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
            inputs
                .positive_size(Setting::MaxAssetBytes, 10_485_760)
                .map_err(|error| error.to_string())
        });
        let refusal = "plainbase.toml: 1: maxAssetBytes has type STRING rather than INTEGER";
        assert_eq!(results, [Err(refusal.to_owned()), Err(refusal.to_owned())]);
    }

    #[test]
    fn file_getters_accept_native_toml_values() -> Result<(), Box<dyn std::error::Error>> {
        let tree = parse(
            r#"
port = +8_080
maxAssetBytes = 4294967296
host = " server.example "
auth.insecureHttp = false
auth.mcpAllowedHosts = ["a", "", "a", "b"]
empty = []
"#,
        )?;
        let file = FileInputs::new(&tree);
        assert_eq!(file.int("port")?, Some(8080));
        assert_eq!(file.long("maxAssetBytes")?, Some(4_294_967_296));
        assert_eq!(file.string("host")?, Some(" server.example "));
        assert_eq!(file.bool_strict("auth.insecureHttp")?, Some(false));
        assert_eq!(
            file.list("auth.mcpAllowedHosts")?,
            Some(vec!["a".into(), "".into(), "a".into(), "b".into()])
        );
        assert_eq!(file.list("empty")?, Some(Vec::new()));
        Ok(())
    }

    fn assert_wrong_file_type<T>(result: Result<T, DecoderInputError>, expected: &str) {
        assert!(matches!(result, Err(DecoderInputError::WrongType { .. })));
        assert_eq!(
            result.map(|_| ()).map_err(|error| error.to_string()),
            Err(expected.to_owned())
        );
    }

    #[test]
    fn file_getters_report_each_wrong_toml_type() -> Result<(), TomlParseError> {
        for (literal, found) in [
            (r#""true""#, "STRING"),
            ("1", "INTEGER"),
            ("1.0", "FLOAT"),
            ("true", "BOOLEAN"),
            (r#"["member"]"#, "LIST"),
            ("{ nested = 1 }", "OBJECT"),
            ("2024-11-23", "DATETIME"),
            ("12:34:56", "DATETIME"),
            ("2024-11-23T12:34:56", "DATETIME"),
            ("2024-11-23T12:34:56Z", "DATETIME"),
        ] {
            let tree = parse(&format!("value = {literal}"))?;
            let file = FileInputs::new(&tree);
            for (expected, result) in [
                ("INTEGER", file.int("value").map(|_| ())),
                ("INTEGER", file.long("value").map(|_| ())),
                ("STRING", file.string("value").map(|_| ())),
                ("BOOLEAN", file.bool_strict("value").map(|_| ())),
                ("LIST", file.list("value").map(|_| ())),
            ] {
                if found != expected {
                    assert_wrong_file_type(
                        result,
                        &format!(
                            "plainbase.toml: 1: value has type {found} rather than {expected}"
                        ),
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn file_string_lists_refuse_numbered_tables_and_nonstring_members() -> Result<(), TomlParseError>
    {
        let tree = parse(r#"value = { "3" = "third", "0" = "first", note = "label" }"#)?;
        assert_wrong_file_type(
            FileInputs::new(&tree).list("value"),
            "plainbase.toml: 1: value has type OBJECT rather than LIST",
        );
        for (literal, found) in [
            ("1", "INTEGER"),
            ("1.0", "FLOAT"),
            ("true", "BOOLEAN"),
            ("[]", "LIST"),
            ("{}", "OBJECT"),
            ("2024-11-23", "DATETIME"),
        ] {
            let tree = parse(&format!("value = [\"first\",\n  {literal}\n]"))?;
            assert_wrong_file_type(
                FileInputs::new(&tree).list("value"),
                &format!(
                    "plainbase.toml: 2: value has type list of {found} rather than list of STRING"
                ),
            );
        }
        Ok(())
    }

    #[test]
    fn file_integers_keep_toml_syntax_and_signed_widths() -> Result<(), Box<dyn std::error::Error>>
    {
        for (literal, expected) in [
            ("-2147483648", i32::MIN),
            ("2147483647", i32::MAX),
            ("0x1f90", 8080),
            ("0o17", 15),
            ("0b101", 5),
        ] {
            let tree = parse(&format!("value = {literal}"))?;
            assert_eq!(FileInputs::new(&tree).int("value")?, Some(expected));
        }
        for (literal, expected) in [
            ("-9223372036854775808", i64::MIN),
            ("9223372036854775807", i64::MAX),
        ] {
            let tree = parse(&format!("value = {literal}"))?;
            assert_eq!(FileInputs::new(&tree).long("value")?, Some(expected));
        }
        for literal in ["2147483648", "-2147483649"] {
            let tree = parse(&format!("value = {literal}"))?;
            let result = FileInputs::new(&tree).int("value");
            assert!(matches!(
                result,
                Err(DecoderInputError::IntegerRange { .. })
            ));
            assert_eq!(
                result.map_err(|error| error.to_string()),
                Err(format!(
                    "plainbase.toml: 1: value has type out-of-range value {literal} rather than 32-bit integer"
                ))
            );
        }
        for literal in ["9223372036854775808", "-9223372036854775809"] {
            assert!(matches!(
                parse(&format!("value = {literal}")),
                Err(TomlParseError::Syntax { .. })
            ));
        }
        Ok(())
    }

    #[test]
    fn jvm_integer_spellings_in_quotes_are_toml_strings() -> Result<(), TomlParseError> {
        for literal in [
            r#""8080d""#,
            r#""8080f""#,
            r#""0x1p3""#,
            r#""NaN""#,
            r#""Infinity""#,
            r#""٤٢""#,
            r#""\u001c42""#,
        ] {
            let tree = parse(&format!("value = {literal}"))?;
            let file = FileInputs::new(&tree);
            let expected = "plainbase.toml: 1: value has type STRING rather than INTEGER";
            assert_wrong_file_type(file.int("value"), expected);
            assert_wrong_file_type(file.long("value"), expected);
        }
        Ok(())
    }

    #[test]
    fn environment_integers_use_rusts_standard_parser() -> Result<(), TomlParseError> {
        let tree = parse("")?;
        for (raw, expected) in [
            ("+42", Some(42)),
            ("-9223372036854775808", Some(i64::MIN)),
            ("9223372036854775807", Some(i64::MAX)),
            ("9223372036854775808", None),
            (" 42 ", None),
            ("٤٢", None),
            ("8_080", None),
            ("0x1f90", None),
            ("2.9", None),
            ("1e2", None),
        ] {
            let env = IndexMap::from([("PLAINBASE_MAX_ASSET_BYTES".to_owned(), raw.to_owned())]);
            let inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
            let actual = inputs.long(Setting::MaxAssetBytes);
            let expected = expected.map(Some).ok_or_else(|| {
                format!("PLAINBASE_MAX_ASSET_BYTES must be an integer, got '{raw}'")
            });
            assert_eq!(actual.map_err(|error| error.to_string()), expected);
        }
        Ok(())
    }

    fn toml_for(case: &Case) -> &str {
        let adapt: IndexMap<_, _> = LOOKUP_INPUTS
            .split_terminator('\n')
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('\t'))
            .collect();
        assert_eq!(adapt.len(), 3);
        adapt.get(case.id).copied().unwrap_or(&case.hocon)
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
            Operation::Decode => unreachable!("selection cases are filtered out"),
        })
    }

    #[test]
    fn typed_getters_match_every_jvm_getter_row() -> Result<(), TomlParseError> {
        let empty = parse("")?;
        let cases: Vec<_> = decoder::cases()
            .into_iter()
            .filter(|case| case.operation != Operation::Decode)
            .collect();
        assert_eq!(cases.len(), 15);
        for case in cases {
            let tree = if case.category == "null" {
                assert!(
                    matches!(parse(&case.hocon), Err(TomlParseError::Syntax { .. })),
                    "{}",
                    case.id
                );
                &empty
            } else {
                &parse(&case.hocon)?
            };
            let actual =
                observe_getter(FileInputs::new(tree), &case).map_err(|error| error.to_string());
            let expected = match case.expected {
                Ok(Value::Bool(true)) if case.category == "null" => {
                    assert_eq!(case.operation, Operation::GetIsNull);
                    None
                }
                Ok(value) => Some(value),
                Err(error) => {
                    assert!(error.class.ends_with("$Missing") || error.class.ends_with("$Null"));
                    None
                }
            };
            assert_eq!(actual, Ok(expected), "{}", case.id);
        }
        Ok(())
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
                parse(toml_for(&case))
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
                Err(error) => {
                    let expected = if case.id == "early-file-error-beats-later-env" {
                        "plainbase.toml: 1: auth.insecureHttp has type STRING rather than BOOLEAN"
                            .to_owned()
                    } else {
                        error.message.replacen("plainbase.conf", ORACLE_ORIGIN, 1)
                    };
                    assert_eq!(
                        result.map_err(|error| error.to_string()),
                        Err(expected),
                        "{}",
                        case.id
                    );
                }
            }
        }
        assert_eq!(checked, 15);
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
    fn literal_table_keys_and_non_table_ancestors_do_not_match_dotted_paths() {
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
