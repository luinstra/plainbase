//! Decodes environment and TOML inputs into a typed configuration with provenance.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::{
    compat,
    content::{Nfc, TreePath},
    discussion::is_reserved_top_segment,
    page::PageId,
    root::{HistoryMode, ReservedSegments, Root, RootBackend, RootName},
    service::{CommitGlob, CommitGlobError},
    theming::{ThemeLeaf, ThemeName, ThemeSelection, shipped_names},
};
use plainbase_fs::{GlobError, IgnoreGlob, literal_prefix};

use crate::config_boot_inspector::path_text;
use crate::net::RemoteAddress;
use crate::{
    AuthConfig, AuthMode, AuthModeError, ConfigInput, ConfigInputCatalog, ConfigInputProvenance,
    ConfigInputRecord, ConfigInputRecordError, ConfigRootProvenance, ConfigSource,
    ConfigValuePolicy, DecodedConfiguration, GitConfig, IgnoredInputReason, InputPathBase,
    InputSource, InputValue, InputVerification, MISSING_S3_CREDENTIALS_MESSAGE, PlainbaseConfig,
    ResolvedStatePaths, RootField, RootLeaf, RootPolicy, RootsConfig, RootsConfigError,
    RootsOrigin, Setting, StatePathSource, StatePathsError, StorageBackend, StorageBackendError,
    StorageConfig, ThemeConfig, ThemeKeyRejection, ThemeRejectionReason, TomlNode, TomlTable,
    TomlTree, TomlValue, invocation_path, resolve_state_paths,
};

/// Decodes typed configuration without observing the filesystem or wiring the application.
#[derive(Debug)]
pub struct ConfigDecoder;

impl ConfigDecoder {
    /// Resolves parsed operator and managed sources with the captured environment and invocation directory.
    pub fn decode(
        env: &IndexMap<String, String>,
        sources: &ConfigSources,
        invocation_cwd: &Path,
    ) -> Result<DecodedConfiguration, DecoderInputError> {
        use Setting::{
            ContentDir, GitEnabled, Host, InsecureHttp, MaxAssetBytes, MaxWriteBodyBytes, Port,
            Public,
        };

        let mut inputs = DecoderInputs::new(env, &sources.operator, invocation_cwd);
        let content_dir_env = inputs.env(ContentDir);
        // The operator path is read eagerly even when the environment supplies the content directory.
        let content_dir_file = inputs.string(ContentDir)?;
        let insecure_http = inputs.pick(
            InsecureHttp,
            inputs.bool(InsecureHttp)?,
            |inputs| inputs.file_bool(InsecureHttp),
            false,
        )?;
        let content_dir_raw = inputs.pick(
            ContentDir,
            content_dir_env,
            |_| Ok(content_dir_file),
            "./content",
        )?;
        let content_dir = inputs.path(ContentDir, content_dir_raw)?;
        let storage = build_storage(&mut inputs, insecure_http)?;
        let public = inputs.pick(
            Public,
            inputs.bool(Public)?.filter(|on| *on),
            |inputs| inputs.file_bool(Public),
            false,
        )?;
        let roots = RootsConfigParser::parse(sources, &content_dir, &storage, public, &mut inputs)?;
        if public && storage.backend == StorageBackend::Object {
            return Err(DecoderInputError::PublicWithObjectStorage);
        }
        let git_enabled = inputs.pick(
            GitEnabled,
            inputs.bool(GitEnabled)?.map(Some),
            |inputs| inputs.file_bool(GitEnabled).map(|value| value.map(Some)),
            None,
        )?;
        if public && git_enabled == Some(true) {
            return Err(DecoderInputError::PublicWithGitEnabled);
        }
        RootsConfigParser::require_coherent_main_history(&roots, git_enabled)?;
        let config = PlainbaseConfig {
            content_dir,
            content_dir_source: content_dir_source(content_dir_env, content_dir_file),
            storage,
            data_dir: inputs.state_paths()?,
            host: inputs
                .pick(
                    Host,
                    inputs.env(Host),
                    |inputs| inputs.string(Host),
                    PlainbaseConfig::DEFAULT_HOST,
                )?
                .to_owned(),
            port: inputs.pick(
                Port,
                inputs
                    .long(Port)?
                    .map(|value| to_int_in_range(value, env_name(Port)?))
                    .transpose()?,
                |inputs| inputs.int(Port),
                PlainbaseConfig::DEFAULT_PORT,
            )?,
            max_write_body_bytes: inputs.positive_size(
                MaxWriteBodyBytes,
                PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES,
            )?,
            max_asset_bytes: inputs
                .positive_size(MaxAssetBytes, PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES)?,
            git: build_git(&mut inputs, git_enabled)?,
            auth: build_auth(&mut inputs, insecure_http, &roots, public)?,
            public,
            theme: parse_theme(&mut inputs, roots.list())?,
            roots: Arc::new(roots),
        };
        let provenance = inputs.provenance(&config, sources)?;
        Ok(DecodedConfiguration { config, provenance })
    }
}

fn parse_theme(
    inputs: &mut DecoderInputs<'_>,
    roots: &[Root],
) -> Result<ThemeConfig, DecoderInputError> {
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
    let Some(table) = theme_block(key, parent, &mut config.rejections) else {
        return Ok(config);
    };

    // Diagnostics follow light then dark even when the file declares dark first.
    config.selection = ThemeSelection {
        light: theme_leaf(inputs, Setting::ThemeLight, &mut config.rejections)?,
        dark: theme_leaf(inputs, Setting::ThemeDark, &mut config.rejections)?,
    };
    if let Some(named) = table.get("named") {
        config.named = named_themes(named, &mut config.rejections);
    }
    if let Some(assigned) = table.get("roots") {
        config.roots = root_themes(assigned, &config.named, roots, &mut config.rejections);
    }
    Ok(config)
}

/// The table `node` holds, or `None` after recording that it holds another type.
fn theme_block<'t>(
    key: &str,
    node: &'t TomlNode,
    rejections: &mut Vec<ThemeKeyRejection>,
) -> Option<&'t TomlTable> {
    if let TomlValue::Table(table) = node.value() {
        return Some(table);
    }
    rejections.push(ThemeKeyRejection {
        key: key.to_owned(),
        reason: ThemeRejectionReason::NotABlock,
        value_type: Some(file_type(node.value()).to_owned()),
    });
    None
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
    Ok(checked_leaf(key, value, rejections))
}

/// The leaf `value` selects, or `None` after recording why it selects none.
fn checked_leaf(
    key: &str,
    value: &TomlValue,
    rejections: &mut Vec<ThemeKeyRejection>,
) -> Option<ThemeLeaf> {
    let (reason, value_type) = match value {
        // Blank counts U+001C to U+001F as whitespace and U+0085 not, unlike `str::trim`.
        TomlValue::String(raw) if compat::is_blank(raw) => (ThemeRejectionReason::Blank, None),
        // Report the reserved override name before general leaf validation rejects it.
        TomlValue::String(raw) if ThemeLeaf::names_override(raw) => {
            (ThemeRejectionReason::OverrideName, None)
        }
        TomlValue::String(raw) => {
            if let Some(leaf) = ThemeLeaf::of(raw) {
                return Some(leaf);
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
    None
}

/// The pairs under `theme.named` in config order. Unknown keys in a pair are ignored, as in `[theme]`.
fn named_themes(
    node: &TomlNode,
    rejections: &mut Vec<ThemeKeyRejection>,
) -> Vec<(ThemeName, ThemeSelection)> {
    let Some(table) = theme_block("theme.named", node, rejections) else {
        return Vec::new();
    };
    let mut named = Vec::new();
    for (raw, node) in table.iter() {
        let Some(name) = ThemeName::of(raw) else {
            // A quoted key can hold any text, so only a reserved word is named in the warning.
            let key = if ThemeName::RESERVED.contains(&raw) {
                format!("theme.named.{raw}")
            } else {
                "theme.named".to_owned()
            };
            rejections.push(ThemeKeyRejection {
                key,
                reason: ThemeRejectionReason::NotAName,
                value_type: None,
            });
            continue;
        };
        let key = format!("theme.named.{raw}");
        let Some(pair) = theme_block(&key, node, rejections) else {
            continue;
        };
        let mut side = |mode: &str| {
            pair.get(mode)
                .and_then(|node| checked_leaf(&format!("{key}.{mode}"), node.value(), rejections))
        };
        let selection = ThemeSelection {
            light: side("light"),
            dark: side("dark"),
        };
        named.push((name, selection));
    }
    named
}

/// The `theme.roots` assignments in config order that name a configured root and a declared or shipped pair.
fn root_themes(
    node: &TomlNode,
    named: &[(ThemeName, ThemeSelection)],
    roots: &[Root],
    rejections: &mut Vec<ThemeKeyRejection>,
) -> Vec<(RootName, ThemeName)> {
    let Some(table) = theme_block("theme.roots", node, rejections) else {
        return Vec::new();
    };
    let mut assigned = Vec::new();
    for (raw, node) in table.iter() {
        let root = RootName::of(raw);
        // A quoted key can hold any text, so only a root-name-shaped key is named in the warning.
        let key = root.as_ref().map_or_else(
            || "theme.roots".to_owned(),
            |root| format!("theme.roots.{root}"),
        );
        let configured = root.filter(|root| roots.iter().any(|known| &known.name == root));
        let (reason, value_type) = match (configured, node.value()) {
            (None, _) => (ThemeRejectionReason::UnknownRoot, None),
            (Some(root), TomlValue::String(theme)) => {
                let listed = named
                    .iter()
                    .find(|(name, _)| name.value() == theme)
                    .map(|(name, _)| name.clone())
                    .or_else(|| {
                        ThemeName::of(theme).filter(|_| shipped_names().any(|name| name == theme))
                    });
                match listed {
                    Some(name) => {
                        assigned.push((root, name));
                        continue;
                    }
                    None => (ThemeRejectionReason::UnknownTheme, None),
                }
            }
            (Some(_), value) => (
                ThemeRejectionReason::NotAString,
                Some(file_type(value).to_owned()),
            ),
        };
        rejections.push(ThemeKeyRejection {
            key,
            reason,
            value_type,
        });
    }
    assigned
}

fn content_dir_source(env_value: Option<&str>, file_value: Option<&str>) -> ConfigSource {
    if env_value.is_some() {
        ConfigSource::Env
    } else if file_value.is_some() {
        ConfigSource::File
    } else {
        ConfigSource::Default
    }
}

fn build_git(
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

fn build_auth(
    inputs: &mut DecoderInputs<'_>,
    insecure_http: bool,
    roots: &RootsConfig,
    public: bool,
) -> Result<AuthConfig, DecoderInputError> {
    use Setting::{
        AuthMode as Mode, McpAllowedHosts, McpAllowedOrigins, ProxyIdentityHeader, ProxySecret,
        TrustedProxy,
    };

    // Keep this read order because the first invalid input is the one reported to the operator.
    let mode = AuthMode::parse(inputs.pick(
        Mode,
        inputs.env(Mode).map(Some),
        |inputs| inputs.string(Mode).map(|value| value.map(Some)),
        None,
    )?)?;
    if public {
        match mode {
            AuthMode::Off => {}
            AuthMode::Builtin => return Err(DecoderInputError::PublicWithBuiltinAuth),
            AuthMode::Proxy => return Err(DecoderInputError::PublicWithProxyAuth),
        }
    }
    Ok(AuthConfig {
        mode,
        trusted_proxy_cidrs: require_parseable_cidrs(inputs.pick(
            TrustedProxy,
            inputs.env(TrustedProxy).map(to_comma_list),
            |inputs| inputs.list(TrustedProxy),
            Vec::new(),
        )?)?,
        insecure_http,
        agent_direct_commit_globs: require_parseable_globs(main_direct_commit_globs(inputs)?)?,
        agent_direct_commit_globs_by_root: build_direct_commit_globs_by_root(inputs, roots)?,
        proxy_secret: inputs
            .pick(
                ProxySecret,
                inputs.env(ProxySecret).map(Some),
                |inputs| inputs.string(ProxySecret).map(|value| value.map(Some)),
                None,
            )?
            .map(str::to_owned),
        proxy_identity_header: {
            let raw = inputs.pick(
                ProxyIdentityHeader,
                inputs.env(ProxyIdentityHeader),
                |inputs| inputs.string(ProxyIdentityHeader),
                "",
            )?;
            let header = compat::trim(raw);
            if header.is_empty() {
                PlainbaseConfig::DEFAULT_PROXY_IDENTITY_HEADER.to_owned()
            } else {
                header.to_owned()
            }
        },
        mcp_allowed_hosts: inputs.pick(
            McpAllowedHosts,
            inputs.env(McpAllowedHosts).map(to_comma_list),
            |inputs| inputs.list(McpAllowedHosts),
            Vec::new(),
        )?,
        mcp_allowed_origins: inputs.pick(
            McpAllowedOrigins,
            inputs.env(McpAllowedOrigins).map(to_comma_list),
            |inputs| inputs.list(McpAllowedOrigins),
            Vec::new(),
        )?,
    })
}

fn build_storage(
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
    // The same blank predicate governs both the bucket and the credentials.
    let bucket = inputs.pick(
        S3Bucket,
        inputs.env(S3Bucket),
        |inputs| inputs.string(S3Bucket),
        "",
    )?;
    if compat::is_blank(bucket) {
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
    if compat::is_blank(access_key_id) || compat::is_blank(secret_access_key) {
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

fn require_tree_path_prefix(prefix: &str) -> Result<(), DecoderInputError> {
    // TreePath validates the shape. Object keys still use the operator's original spelling.
    TreePath::of(prefix)
        .map(|_| ())
        .ok_or_else(|| DecoderInputError::InvalidObjectPrefix(prefix.to_owned()))
}

fn require_parseable_cidrs(cidrs: Vec<String>) -> Result<Vec<String>, DecoderInputError> {
    if let Some(cidr) = cidrs
        .iter()
        .find(|cidr| !RemoteAddress::is_parseable_cidr(cidr))
    {
        return Err(DecoderInputError::InvalidTrustedProxyCidr(cidr.to_owned()));
    }
    Ok(cidrs)
}

fn require_parseable_globs(globs: Vec<String>) -> Result<Vec<String>, DecoderInputError> {
    for glob in &globs {
        // Parsing only checks the grammar here. The declaring root is attached when building its policy.
        CommitGlob::parse(glob, RootName::PRIMARY)?;
    }
    Ok(globs)
}

fn main_direct_commit_globs(
    inputs: &mut DecoderInputs<'_>,
) -> Result<Vec<String>, DecoderInputError> {
    use Setting::AgentDirectCommitGlobs;

    let from_env = inputs.env(AgentDirectCommitGlobs).map(to_comma_list);
    // All three sources must be read before deciding. A malformed file list still refuses with an env override.
    let from_file = inputs.list(AgentDirectCommitGlobs)?;
    let primary = RootPolicy {
        root: RootName::PRIMARY,
    };
    let from_block = inputs.file().list(&primary.id())?;
    if let Some(globs) = from_block {
        // Combining declarations could widen unreviewed commit authority or discard an intended policy.
        if from_env.is_some() {
            return Err(DecoderInputError::PrimaryGlobEnvironmentConflict);
        }
        if from_file.is_some() {
            return Err(DecoderInputError::PrimaryGlobFileConflict);
        }
        inputs.policy(&primary.root, &globs, true)?;
        return Ok(globs);
    }
    inputs.pick(
        AgentDirectCommitGlobs,
        from_env,
        |_| Ok(from_file),
        Vec::new(),
    )
}

fn build_direct_commit_globs_by_root(
    inputs: &mut DecoderInputs<'_>,
    roots: &RootsConfig,
) -> Result<IndexMap<RootName, Vec<String>>, DecoderInputError> {
    let file = inputs.file();
    let mut policies = IndexMap::new();
    let Some(table) = file.table(ConfigInputCatalog::ROOT_POLICIES_PATH)? else {
        return Ok(policies);
    };
    let registered: IndexSet<_> = roots.list().iter().map(|root| &root.name).collect();
    for (key, _) in table.iter() {
        let name = RootName::of(key)
            .ok_or_else(|| DecoderInputError::InvalidPolicyRootName(key.to_owned()))?;
        if !registered.contains(&name) {
            return Err(DecoderInputError::UnconfiguredPolicyRoot {
                key: key.to_owned(),
                declared: registered
                    .iter()
                    .map(|root| root.value())
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        if name == RootName::PRIMARY {
            continue;
        }
        let policy = RootPolicy { root: name };
        let from_file = file.list(&policy.id())?;
        let present = from_file.is_some();
        let globs = require_parseable_globs(from_file.unwrap_or_default())?;
        inputs.policy(&policy.root, &globs, present)?;
        policies.insert(policy.root, globs);
    }
    Ok(policies)
}

fn to_int_in_range(value: i64, key: &str) -> Result<i32, DecoderInputError> {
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
struct DecoderInputs<'a> {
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
    fn new(environment: &'a IndexMap<String, String>, file: &'a TomlTree, cwd: &'a Path) -> Self {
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
    fn file(&self) -> FileInputs<'a> {
        self.file
    }

    fn cwd(&self) -> &'a Path {
        self.cwd
    }

    /// Returns the environment value, including an explicitly empty value.
    fn env(&self, setting: Setting) -> Option<&'a str> {
        ConfigInputCatalog::environment(self.environment, setting)
    }

    /// Reads the selected TOML string.
    fn string(&self, setting: Setting) -> Result<Option<&'a str>, DecoderInputError> {
        self.file.string(file_path(setting)?)
    }

    /// Reads the selected file key as a range-checked 32-bit integer.
    fn int(&self, setting: Setting) -> Result<Option<i32>, DecoderInputError> {
        self.file.int(file_path(setting)?)
    }

    /// Reads the selected file key as an ordered list of strings.
    fn list(&self, setting: Setting) -> Result<Option<Vec<String>>, DecoderInputError> {
        self.file.list(file_path(setting)?)
    }

    /// Reads the selected TOML boolean.
    fn file_bool(&self, setting: Setting) -> Result<Option<bool>, DecoderInputError> {
        self.file.bool_strict(file_path(setting)?)
    }

    /// Reads the environment's strict boolean tokens using the environment name as the diagnostic label.
    fn bool(&self, setting: Setting) -> Result<Option<bool>, DecoderInputError> {
        self.env(setting)
            .map(|raw| parse_boolean(raw, env_name(setting)?))
            .transpose()
    }

    /// Reads a signed 64-bit decimal environment integer.
    fn long(&self, setting: Setting) -> Result<Option<i64>, DecoderInputError> {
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
    fn path(&mut self, setting: Setting, raw: &str) -> Result<PathBuf, DecoderInputError> {
        // A Unix path cannot hold NUL. Resolving relative paths never follows links or consults the process CWD.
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
    fn theme_present(&mut self, setting: Setting) -> Result<bool, DecoderInputError> {
        let present = self.file.has_path(file_path(setting)?);
        self.selected.insert(setting, file_source(present));
        Ok(present)
    }

    /// Records a root's direct-commit policy for the final provenance snapshot.
    fn policy(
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
    fn root(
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
    fn pick<T>(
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

    /// Selects a size: a nonpositive environment value is refused, a nonpositive file value becomes the default.
    fn positive_size(&mut self, setting: Setting, default: i64) -> Result<i64, DecoderInputError> {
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
    fn record_presence(&mut self, setting: Setting) -> InputSource {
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
    fn state_paths(&mut self) -> Result<PathBuf, DecoderInputError> {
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
    fn provenance(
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
            Public => InputValue::Bool(config.public),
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

struct RootsConfigParser;

impl RootsConfigParser {
    fn parse(
        sources: &ConfigSources,
        content_dir: &Path,
        storage: &StorageConfig,
        public: bool,
        inputs: &mut DecoderInputs<'_>,
    ) -> Result<RootsConfig, DecoderInputError> {
        let operator = inputs.file();
        let declared_present = operator.has_path(ConfigInputCatalog::ROOTS_PATH);
        let mut declared =
            Self::parse_root_block(operator, inputs, InputSource::OperatorFile, public)?;
        let managed = Self::parse_root_block(
            FileInputs::new(&sources.managed),
            inputs,
            sources.managed_source,
            public,
        )?;
        // An empty managed table has the same topology as an absent managed document.
        if !declared_present && managed.is_empty() {
            let synthesized = RootsConfig::synthesized(content_dir, storage);
            if !public {
                return Ok(synthesized);
            }
            let primary = Self::apply_public_mode(synthesized.primary().clone(), public);
            return Ok(RootsConfig::of(
                vec![primary],
                RootsOrigin::Synthesized,
                false,
                IndexSet::new(),
            )?);
        }
        if storage.backend == StorageBackend::Object {
            return Err(DecoderInputError::RootsWithObjectStorage);
        }
        if declared_present && !declared.iter().any(|root| root.name == RootName::PRIMARY) {
            return Err(DecoderInputError::MissingDeclaredPrimary);
        }
        if managed.iter().any(|root| root.name == RootName::PRIMARY) {
            return Err(DecoderInputError::ManagedPrimary);
        }

        let managed_names: IndexSet<_> = managed.iter().map(|root| root.name.clone()).collect();
        let overlap: Vec<_> = declared
            .iter()
            .filter(|root| managed_names.contains(&root.name))
            .map(|root| root.name.value())
            .collect();
        if !overlap.is_empty() {
            return Err(DecoderInputError::OverlappingRoots(overlap.join(", ")));
        }
        if !declared_present {
            declared.push(Self::apply_public_mode(
                RootsConfig::synthesized(content_dir, storage)
                    .primary()
                    .clone(),
                public,
            ));
        }
        declared.extend(managed);
        Ok(RootsConfig::of(
            declared,
            RootsOrigin::Explicit,
            declared_present,
            managed_names,
        )?)
    }

    fn apply_public_mode(root: Root, public: bool) -> Root {
        if public {
            Root {
                editable: false,
                discussions_enabled: false,
                history: HistoryMode::Off,
                ..root
            }
        } else {
            root
        }
    }

    fn require_coherent_main_history(
        roots: &RootsConfig,
        git_enabled: Option<bool>,
    ) -> Result<(), DecoderInputError> {
        match (roots.primary().history, git_enabled) {
            (HistoryMode::Native, Some(false)) => {
                Err(DecoderInputError::NativeHistoryWithGitDisabled)
            }
            (HistoryMode::Off, Some(true)) => Err(DecoderInputError::OffHistoryWithGitEnabled),
            _ => Ok(()),
        }
    }

    fn parse_root_block(
        file: FileInputs<'_>,
        inputs: &mut DecoderInputs<'_>,
        source: InputSource,
        public: bool,
    ) -> Result<Vec<Root>, DecoderInputError> {
        let Some(table) = file.table(ConfigInputCatalog::ROOTS_PATH)? else {
            return Ok(Vec::new());
        };
        // The document's first-appearance order defines rank, even when docs is not first.
        table
            .iter()
            .map(|(key, node)| Self::parse_root(key, node, file, inputs, source, public))
            .collect()
    }

    fn parse_root(
        key: &str,
        node: &TomlNode,
        file: FileInputs<'_>,
        inputs: &mut DecoderInputs<'_>,
        source: InputSource,
        public: bool,
    ) -> Result<Root, DecoderInputError> {
        use RootField::*;

        // Give the permalink ambiguity diagnostic before the general slug refusal.
        if PageId::of(key).is_some() {
            return Err(DecoderInputError::PageIdRootName(key.to_owned()));
        }
        let name =
            RootName::of(key).ok_or_else(|| DecoderInputError::InvalidRootName(key.to_owned()))?;
        if ReservedSegments::is_reserved(&name) {
            return Err(DecoderInputError::ReservedRootName(key.to_owned()));
        }
        if !matches!(node.value(), TomlValue::Table(_)) {
            return Err(DecoderInputError::RootEntryNotTable {
                key: key.to_owned(),
                found: file_type(node.value()),
            });
        }
        let prefix = format!("roots.{key}");
        let mut fields = RootInputs {
            file,
            prefix: &prefix,
            selected: IndexSet::new(),
        };
        let backend = fields.string(Backend)?.map_or("local", compat::trim);
        // None of the letters in "local" have non-ASCII case equivalents, so ASCII folding is enough.
        if !backend.eq_ignore_ascii_case("local") {
            return Err(DecoderInputError::UnknownRootBackend {
                key: key.to_owned(),
                backend: backend.to_owned(),
            });
        }
        let raw = fields
            .string(Path)?
            .filter(|raw| !compat::is_blank(raw))
            .ok_or_else(|| DecoderInputError::MissingRootPath(key.to_owned()))?;
        let is_primary = name == RootName::PRIMARY;
        let history =
            Self::parse_history_mode(key, fields.string(History)?)?.unwrap_or(if is_primary {
                HistoryMode::Auto
            } else {
                HistoryMode::Off
            });
        if !is_primary && history == HistoryMode::Auto {
            return Err(DecoderInputError::AutoHistoryOnExtra(key.to_owned()));
        }
        // Refuse NUL in the path before reading the remaining policy fields.
        if raw.contains('\0') {
            return Err(StatePathsError::InvalidPath {
                input: raw.to_owned(),
            }
            .into());
        }
        let path = std::path::Path::new(raw);
        let root = Root {
            name,
            backend: RootBackend::Local {
                path: invocation_path(path, inputs.cwd()),
            },
            editable: fields.boolean(Editable)?.unwrap_or(is_primary),
            history,
            display_name: fields
                .string(DisplayName)?
                .map(|raw| Self::parse_display_name(&fields.key(DisplayName), raw))
                .transpose()?,
            includes: Self::parse_root_globs(&mut fields, Includes)?,
            excludes: Self::parse_root_globs(&mut fields, Excludes)?.unwrap_or_default(),
            folder_labels: Self::parse_folder_labels(&mut fields)?,
            discussions_enabled: fields.boolean(DiscussionsEnabled)?.unwrap_or(true),
        };
        let root = Self::apply_public_mode(root, public);
        inputs.root(&root, &fields.selected, source, invocation_base(path))?;
        Ok(root)
    }

    fn parse_history_mode(
        key: &str,
        raw: Option<&str>,
    ) -> Result<Option<HistoryMode>, DecoderInputError> {
        let Some(token) = raw.map(compat::trim).filter(|token| !token.is_empty()) else {
            return Ok(None);
        };
        let mode = HistoryMode::ENTRIES.into_iter().find(|mode| {
            // Of these mode names' letters, only I has non-ASCII case equivalents (U+0130, U+0131).
            token.chars().count() == mode.name().len()
                && token
                    .chars()
                    .zip(mode.name().chars())
                    .all(|(actual, expected)| {
                        actual.eq_ignore_ascii_case(&expected)
                            || (expected == 'I' && matches!(actual, '\u{0130}' | '\u{0131}'))
                    })
        });
        mode.map(Some)
            .ok_or_else(|| DecoderInputError::UnknownHistoryMode {
                key: key.to_owned(),
                token: token.to_owned(),
            })
    }

    fn parse_root_globs(
        fields: &mut RootInputs<'_>,
        field: RootField,
    ) -> Result<Option<Vec<String>>, DecoderInputError> {
        fields
            .list(field)?
            .map(|globs| {
                let key = fields.key(field);
                globs
                    .into_iter()
                    .enumerate()
                    .map(|(index, raw)| {
                        Self::parse_root_glob(
                            format!("{key}[{index}]"),
                            raw,
                            field == RootField::Includes,
                        )
                    })
                    .collect()
            })
            .transpose()
    }

    fn parse_root_glob(
        key: String,
        raw: String,
        refuse_reserved_prefix: bool,
    ) -> Result<String, DecoderInputError> {
        if raw.is_empty() {
            return Err(DecoderInputError::EmptyRootGlob(key));
        }
        if raw.contains('\\') {
            return Err(DecoderInputError::BackslashInRootGlob { key, raw });
        }
        if raw.starts_with('/') || raw.ends_with('/') {
            return Err(DecoderInputError::AbsoluteRootGlob { key, raw });
        }
        let normalized = Nfc::normalize(&raw);
        if refuse_reserved_prefix
            && literal_prefix(&normalized)
                .first()
                .is_some_and(|segment| is_reserved_top_segment(segment))
        {
            return Err(DecoderInputError::ReservedRootGlobPrefix { key, raw });
        }
        if normalized.split('/').any(|segment| segment == "..") {
            return Err(DecoderInputError::RootGlobTraversal { key, raw });
        }
        // Use the same glob grammar at decode time and when compiling the content policy.
        IgnoreGlob::new(&normalized).map_err(|source| DecoderInputError::RootGlobSyntax {
            key,
            raw,
            source,
        })?;
        Ok(normalized)
    }

    fn parse_folder_labels(
        fields: &mut RootInputs<'_>,
    ) -> Result<IndexMap<String, String>, DecoderInputError> {
        let mut labels = IndexMap::new();
        let Some(table) = fields.labels()? else {
            return Ok(labels);
        };
        let prefix = fields.key(RootField::FolderLabels);
        let mut duplicate = false;
        // Read literal keys in file order, even when they contain dots or normalize to the same path.
        for (raw_path, node) in table.iter() {
            let key = format!("{prefix}.{raw_path}");
            let path = Self::parse_folder_label_path(&key, raw_path)?;
            let TomlValue::String(label) = node.value() else {
                return Err(DecoderInputError::FolderLabelNotString {
                    key,
                    found: file_type(node.value()),
                });
            };
            let label = Self::parse_display_name(&key, label)?;
            duplicate |= labels.insert(path.value(), label).is_some();
        }
        // Report duplicate normalized paths only after all labels have passed individual validation.
        if duplicate {
            return Err(DecoderInputError::DuplicateFolderLabelPaths(prefix));
        }
        Ok(labels)
    }

    fn parse_folder_label_path(key: &str, raw: &str) -> Result<TreePath, DecoderInputError> {
        if raw.is_empty() || raw.contains('\\') || raw.starts_with('/') || raw.ends_with('/') {
            return Err(DecoderInputError::InvalidFolderLabelSeparators {
                key: key.to_owned(),
                raw: raw.to_owned(),
            });
        }
        if raw.contains(['*', '?', '[', ']', '{', '}']) {
            return Err(DecoderInputError::FolderLabelMetacharacters {
                key: key.to_owned(),
                raw: raw.to_owned(),
            });
        }
        // TreePath applies NFC and rejects dot, parent and empty segments.
        TreePath::of(raw).ok_or_else(|| DecoderInputError::InvalidFolderLabelPath {
            key: key.to_owned(),
            raw: raw.to_owned(),
        })
    }

    fn parse_display_name(key: &str, raw: &str) -> Result<String, DecoderInputError> {
        // ISO controls include both C0 and C1, so check before trimming could erase them.
        if raw.chars().any(char::is_control) {
            return Err(DecoderInputError::DisplayNameControls(key.to_owned()));
        }
        let value = compat::trim(raw);
        if value.is_empty() {
            return Err(DecoderInputError::BlankDisplayName(key.to_owned()));
        }
        Ok(value.to_owned())
    }
}

// The validated root has a finite leaf vocabulary. Record each explicitly selected leaf as it is read.
struct RootInputs<'a> {
    file: FileInputs<'a>,
    prefix: &'a str,
    selected: IndexSet<RootField>,
}

impl<'a> RootInputs<'a> {
    fn key(&self, field: RootField) -> String {
        format!("{}.{}", self.prefix, field.path())
    }

    fn string(&mut self, field: RootField) -> Result<Option<&'a str>, DecoderInputError> {
        let value = self.file.string(&self.key(field))?;
        Ok(self.record(field, value))
    }

    fn boolean(&mut self, field: RootField) -> Result<Option<bool>, DecoderInputError> {
        let value = self.file.bool_strict(&self.key(field))?;
        Ok(self.record(field, value))
    }

    fn list(&mut self, field: RootField) -> Result<Option<Vec<String>>, DecoderInputError> {
        let value = self.file.list(&self.key(field))?;
        Ok(self.record(field, value))
    }

    fn labels(&mut self) -> Result<Option<&'a TomlTable>, DecoderInputError> {
        let field = RootField::FolderLabels;
        let value = self.file.table(&self.key(field))?;
        Ok(self.record(field, value))
    }

    fn record<T>(&mut self, field: RootField, value: Option<T>) -> Option<T> {
        if value.is_some() {
            self.selected.insert(field);
        }
        value
    }
}

/// Splits environment list syntax, preserving member order and duplicates.
fn to_comma_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(compat::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Validates a boolean token with a caller-supplied diagnostic label.
fn parse_boolean(raw: &str, label: &str) -> Result<bool, DecoderInputError> {
    // Trim U+001C to U+001F but not U+0085, and lowercase with full Unicode mapping, before checking the exact
    // four tokens.
    match compat::lowercase(compat::trim(raw)).as_str() {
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
    /// The authentication mode is unknown.
    #[error(transparent)]
    AuthMode(#[from] AuthModeError),
    /// The environment and the primary root's policy both set its direct-commit globs.
    #[error(
        "auth.agentDirectCommit.roots.docs and PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS both declare \
         the primary root's direct-commit globs. Declare the primary root's list ONCE - Plainbase \
         will not guess which of the two you meant, and neither unioning them (which would widen what an \
         agent may commit unreviewed) nor picking a winner (which would drop the other) is safe on an \
         authorization surface."
    )]
    PrimaryGlobEnvironmentConflict,
    /// Two operator file keys set the primary root's direct-commit globs.
    #[error(
        "auth.agentDirectCommit.globs and auth.agentDirectCommit.roots.docs both declare the primary \
         root's direct-commit globs. Declare the primary root's list ONCE (see the note on the roots block)."
    )]
    PrimaryGlobFileConflict,
    /// A direct-commit policy key must use a valid root name.
    #[error(
        "auth.agentDirectCommit.roots.{0} is not a valid root name \
         (a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)*, 2-32 chars)"
    )]
    InvalidPolicyRootName(String),
    /// A direct-commit policy must name a configured root.
    #[error(
        "auth.agentDirectCommit.roots.{key} names no configured root (declared roots: {declared}). \
         A direct-commit glob for a root that does not exist authorizes nothing - fix the name, or remove the entry."
    )]
    UnconfiguredPolicyRoot { key: String, declared: String },
    /// An explicit roots topology requires local storage.
    #[error(
        "[roots] cannot be combined with storage.backend=object in this release: the bucket is the primary root's content \
         authority and a roots block cannot describe it - remove the roots block to keep the object deployment"
    )]
    RootsWithObjectStorage,
    /// An operator roots block must declare the primary root.
    #[error(
        "[roots] must declare a root named 'docs' (the required, reserved primary): [roots.docs] with path = ..."
    )]
    MissingDeclaredPrimary,
    /// The managed document cannot declare the primary root.
    #[error(
        "{managed} must not declare 'docs': primary's directory comes from CONTENT_DIR, or \
         from a [roots] block you wrote yourself in plainbase.toml. `plainbase root` never manages docs.",
        managed = PlainbaseConfig::MANAGED_ROOTS_FILE
    )]
    ManagedPrimary,
    /// Each root name must belong to only one document.
    #[error(
        "root(s) {0} are declared BOTH in plainbase.toml and in {managed}. Declare each root ONCE - \
         Plainbase will not guess which declaration you meant, and merging them field-wise could silently take \
         `editable` from one file and `path` from the other. Remove the duplicate from plainbase.toml, or run \
         `plainbase root remove <name>`.",
        managed = PlainbaseConfig::MANAGED_ROOTS_FILE
    )]
    OverlappingRoots(String),
    /// The assembled roots violate a topology invariant.
    #[error(transparent)]
    Roots(#[from] RootsConfigError),
    /// Native primary history conflicts with explicitly disabled Git.
    #[error(
        "roots.docs.history = native and git.enabled = false contradict each other: one claims primary's git \
         repository, the other turns git off. Set exactly one of them."
    )]
    NativeHistoryWithGitDisabled,
    /// Disabled primary history conflicts with explicitly enabled Git.
    #[error(
        "roots.docs.history = off and git.enabled = true contradict each other: one turns primary's history off, \
         the other forces it on. Set exactly one of them."
    )]
    OffHistoryWithGitEnabled,
    /// Public mode requires auth to be off.
    #[error("public mode cannot be combined with auth.mode=builtin")]
    PublicWithBuiltinAuth,
    /// Public mode requires auth to be off.
    #[error("public mode cannot be combined with auth.mode=proxy")]
    PublicWithProxyAuth,
    /// Public mode requires local storage.
    #[error("public mode cannot be combined with storage.backend=object")]
    PublicWithObjectStorage,
    /// Public mode turns off Git history.
    #[error("public mode cannot be combined with git.enabled=true")]
    PublicWithGitEnabled,
    /// A root name resembling a page ID would make bare page permalinks ambiguous.
    #[error(
        "roots.{0}: a root name may not look like a page id (a 32-hex or UUID string) - \
         it would be ambiguous with a bare /p/{{id}} permalink. Rename this root."
    )]
    PageIdRootName(String),
    /// A root name must be a lowercase slug of the supported length.
    #[error(
        "roots.{0} is not a valid root name (a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)*, 2-32 chars)"
    )]
    InvalidRootName(String),
    /// A root name cannot claim a reserved URL segment.
    #[error(
        "roots.{0}: '{0}' is a reserved segment - Plainbase owns that top-level URL, or expects to. \
         Rename this root by editing the file that declares it (plainbase.toml, or DATA_DIR/{managed}); \
         plainbase root remove cannot run while the config is refused.",
        managed = PlainbaseConfig::MANAGED_ROOTS_FILE
    )]
    ReservedRootName(String),
    /// A root declaration must be a TOML table.
    #[error(
        "roots.{key} must be a block: [roots.{key}] with path = ... (found {found} rather than OBJECT)"
    )]
    RootEntryNotTable { key: String, found: &'static str },
    /// The decoder supports only the local backend for declared roots.
    #[error(
        "Unknown roots.{key}.backend '{backend}' - the only legal value in this release is local \
         (object-backed roots are a recorded v1 scope cut)"
    )]
    UnknownRootBackend { key: String, backend: String },
    /// A root requires a nonblank directory path.
    #[error("roots.{0}.path is required and must be a non-blank directory path")]
    MissingRootPath(String),
    /// A root's history setting must use a supported mode.
    #[error("Unknown roots.{key}.history '{token}' - legal values: off, auto, native")]
    UnknownHistoryMode { key: String, token: String },
    /// Automatic history is limited to the primary root because it can create a repository.
    #[error(
        "roots.{0}.history = auto is not allowed on an extra root: auto detects a repository and may create \
         one, which Plainbase will not do in a tree it does not own. Use `native` to claim an existing \
         repository at that path (Plainbase then refuses to start if it is a linked worktree, a submodule, \
         or somebody else's checkout), or `off` for no history."
    )]
    AutoHistoryOnExtra(String),
    /// A root glob must contain at least one character.
    #[error("{0} must not contain an empty pattern")]
    EmptyRootGlob(String),
    /// A root glob must use forward slash separators.
    #[error("{key} must use / separators and may not contain backslashes: '{raw}'")]
    BackslashInRootGlob { key: String, raw: String },
    /// A root glob must be relative and cannot end with a slash.
    #[error("{key} must be relative and may not start or end with '/': '{raw}'")]
    AbsoluteRootGlob { key: String, raw: String },
    /// An inclusion glob cannot expose the reserved `.plainbase` directory.
    #[error("{key} may not expose the reserved .plainbase directory: '{raw}'")]
    ReservedRootGlobPrefix { key: String, raw: String },
    /// A root glob cannot traverse to a parent directory.
    #[error("{key} may not contain a '..' path segment: '{raw}'")]
    RootGlobTraversal { key: String, raw: String },
    /// The glob matcher rejected a root pattern's syntax.
    #[error("{key} is not a valid glob: '{raw}'")]
    RootGlobSyntax {
        key: String,
        raw: String,
        source: GlobError,
    },
    /// A folder label value must be a TOML string.
    #[error("{key} must be a string (found {found} rather than STRING)")]
    FolderLabelNotString { key: String, found: &'static str },
    /// Folder label paths must stay distinct after NFC normalization.
    #[error("{0} contains duplicate paths after NFC normalization")]
    DuplicateFolderLabelPaths(String),
    /// A folder label key must be a nonempty relative path using forward slashes.
    #[error("{key} must be a non-empty relative folder path using / separators: '{raw}'")]
    InvalidFolderLabelSeparators { key: String, raw: String },
    /// A folder label key must identify an exact path without glob metacharacters.
    #[error("{key} is an exact folder path and may not contain glob metacharacters: '{raw}'")]
    FolderLabelMetacharacters { key: String, raw: String },
    /// A folder label key must satisfy the relative tree path rules.
    #[error("{key} is not a valid relative folder path: '{raw}'")]
    InvalidFolderLabelPath { key: String, raw: String },
    /// A display name cannot contain ISO control characters.
    #[error("{0} may not contain ISO control characters")]
    DisplayNameControls(String),
    /// An explicitly configured display name must be nonblank.
    #[error("{0} must not be blank")]
    BlankDisplayName(String),
    /// The selected environment value does not fit in a signed 32-bit integer.
    #[error("{key} out of range, got '{value}'")]
    IntOutOfRange { key: String, value: i64 },
    /// Path selection retains its argument versus invalid-path diagnostics.
    #[error(transparent)]
    Path(#[from] StatePathsError),
    /// The requested setting has no file key, or state selection has not run.
    #[error("a required config value is missing")]
    RequiredValue,
    /// The caller skipped path selection before recording provenance.
    #[error("no resolved base path for {key}: state path selection has not run")]
    MissingPathBase { key: &'static str },
    /// Root ranks need to fit in the provenance format.
    #[error("Root rank is outside the 32-bit integer range.")]
    RootRank,
    /// Provenance refuses to retain a sensitive value.
    #[error(transparent)]
    Record(#[from] ConfigInputRecordError),
}

/// Typed reads from a TOML document use full dotted paths for diagnostics.
#[derive(Debug, Clone, Copy)]
struct FileInputs<'a> {
    origin: &'a Path,
    table: &'a TomlTable,
}

impl<'a> FileInputs<'a> {
    /// Starts typed reads at the top of a parsed document.
    fn new(tree: &'a TomlTree) -> Self {
        Self {
            origin: tree.origin(),
            table: tree.root(),
        }
    }

    /// Finds a dotted configuration path. Literal keys should be looked up on their table directly.
    fn node(self, path: &str) -> Option<&'a TomlNode> {
        // Presence checks treat a non-table ancestor like an absent leaf.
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
    fn has_path(self, path: &str) -> bool {
        self.node(path).is_some()
    }

    /// Reads a TOML string.
    fn string(self, path: &str) -> Result<Option<&'a str>, DecoderInputError> {
        self.node(path)
            .map(|node| match node.value() {
                TomlValue::String(value) => Ok(value.as_str()),
                value => Err(self.wrong_type(node, path, file_type(value), "STRING")),
            })
            .transpose()
    }

    /// Reads a TOML integer within the signed 32-bit range.
    fn int(self, path: &str) -> Result<Option<i32>, DecoderInputError> {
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
    fn long(self, path: &str) -> Result<Option<i64>, DecoderInputError> {
        self.node(path)
            .map(|node| self.integer(node, path))
            .transpose()
    }

    /// Reads a TOML array of strings in document order.
    fn list(self, path: &str) -> Result<Option<Vec<String>>, DecoderInputError> {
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
    fn bool_strict(self, path: &str) -> Result<Option<bool>, DecoderInputError> {
        self.node(path)
            .map(|node| match node.value() {
                TomlValue::Boolean(value) => Ok(*value),
                value => Err(self.wrong_type(node, path, file_type(value), "BOOLEAN")),
            })
            .transpose()
    }

    fn table(self, path: &str) -> Result<Option<&'a TomlTable>, DecoderInputError> {
        self.node(path)
            .map(|node| match node.value() {
                TomlValue::Table(table) => Ok(table),
                value => Err(self.wrong_type(node, path, file_type(value), "OBJECT")),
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
fn file_type(value: &TomlValue) -> &'static str {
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
    use super::*;
    use crate::TomlParseError;
    use crate::config_input_catalog::oracle::decoder::{self, Case, Operation, Value};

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

    fn decode_sources(
        operator: &str,
        managed: &str,
        env: &IndexMap<String, String>,
    ) -> Result<DecodedConfiguration, DecoderInputError> {
        let sources = ConfigSources::new(
            parse(operator).unwrap(),
            TomlTree::parse(Path::new("roots.toml"), managed.as_bytes()).unwrap(),
        );
        let mut env = env.clone();
        env.insert("DATA_DIR".to_owned(), "state".to_owned());
        ConfigDecoder::decode(&env, &sources, Path::new("/invocation"))
    }

    #[test]
    fn public_switch_false_environment_allows_the_file_to_enable_public() {
        let env = IndexMap::from([("PLAINBASE_PUBLIC".to_owned(), "false".to_owned())]);
        let decoded = decode_sources("public = true", "", &env).unwrap();
        assert!(
            decoded.config.public,
            "decoded public as {}",
            decoded.config.public
        );
        let selected = record(&decoded.provenance, Setting::Public);
        assert_eq!(selected.source(), InputSource::OperatorFile);
        assert_eq!(selected.value(), &InputValue::Bool(true));
    }

    #[test]
    fn public_switch_guards_environment_one_and_default_off() {
        let enabled = IndexMap::from([("PLAINBASE_PUBLIC".to_owned(), "1".to_owned())]);
        for (env, expected, source) in [
            (enabled, true, InputSource::Environment),
            (IndexMap::new(), false, InputSource::Default),
        ] {
            let decoded = decode_sources("", "", &env).unwrap();
            assert_eq!(decoded.config.public, expected);
            let selected = record(&decoded.provenance, Setting::Public);
            assert_eq!(selected.source(), source);
            assert_eq!(selected.value(), &InputValue::Bool(expected));
        }
    }

    #[test]
    fn public_switch_validates_the_environment_before_the_file() {
        let env = IndexMap::from([("PLAINBASE_PUBLIC".to_owned(), "not-a-boolean".to_owned())]);
        let error = decode_sources("public = true", "", &env).unwrap_err();
        assert!(
            matches!(error, DecoderInputError::InvalidBoolean { label, raw }
            if label == "PLAINBASE_PUBLIC" && raw == "not-a-boolean")
        );
    }

    fn root_access(root: &Root) -> (bool, bool, HistoryMode) {
        (root.editable, root.discussions_enabled, root.history)
    }

    fn assert_public_root_provenance(decoded: &DecodedConfiguration) {
        for root in decoded.config.roots.list() {
            for (root_field, expected) in [
                (RootField::Editable, InputValue::Bool(false)),
                (RootField::DiscussionsEnabled, InputValue::Bool(false)),
                (RootField::History, InputValue::Text("off".to_owned())),
            ] {
                let input = ConfigInput::RootLeaf(RootLeaf {
                    root: root.name.clone(),
                    root_field,
                });
                let record = decoded
                    .provenance
                    .records()
                    .iter()
                    .find(|record| *record.input() == input)
                    .unwrap();
                assert_eq!(record.value(), &expected, "{}", input.id());
            }
        }
    }

    #[test]
    fn public_forcing_applies_to_declared_roots_and_their_provenance() {
        let operator = r#"
public = true
[roots.docs]
path = "/docs"
editable = true
discussionsEnabled = true
history = "native"
[roots.notes]
path = "/notes"
editable = true
history = "native"
"#;
        let decoded = decode_sources(operator, "", &IndexMap::new()).unwrap();
        let roots = decoded
            .config
            .roots
            .list()
            .iter()
            .map(root_access)
            .collect::<Vec<_>>();
        assert_eq!(roots, [(false, false, HistoryMode::Off); 2]);
        assert_public_root_provenance(&decoded);
    }

    #[test]
    fn public_forcing_applies_to_the_synthesized_primary_with_or_without_managed_roots() {
        let operator = "public = true";
        let synthesized = decode_sources(operator, "", &IndexMap::new()).unwrap();
        let with_managed = decode_sources(
            operator,
            "[roots.notes]\npath = '/notes'\neditable = true\nhistory = 'native'",
            &IndexMap::new(),
        )
        .unwrap();
        let roots = synthesized
            .config
            .roots
            .list()
            .iter()
            .chain(with_managed.config.roots.list())
            .map(root_access)
            .collect::<Vec<_>>();
        assert_eq!(roots, [(false, false, HistoryMode::Off); 3]);
        assert_eq!(synthesized.config.roots.origin, RootsOrigin::Synthesized);
        assert_eq!(with_managed.config.roots.origin, RootsOrigin::Explicit);
        assert_public_root_provenance(&synthesized);
        assert_public_root_provenance(&with_managed);
    }

    fn assert_public_mode_refusal(operator: &str, env: &IndexMap<String, String>, expected: &str) {
        let observed = decode_sources(operator, "", env).map(|_| ());
        assert!(
            matches!(&observed, Err(error) if error.to_string() == expected),
            "expected {expected:?}, got {observed:?}"
        );
    }

    #[test]
    fn public_mode_refuses_builtin_auth() {
        assert_public_mode_refusal(
            "public = true\n[auth]\nmode = 'builtin'",
            &IndexMap::new(),
            "public mode cannot be combined with auth.mode=builtin",
        );
    }

    #[test]
    fn public_mode_refuses_proxy_auth() {
        let env = IndexMap::from([(
            "PLAINBASE_PROXY_SECRET".to_owned(),
            "test-secret".to_owned(),
        )]);
        assert_public_mode_refusal(
            "public = true\n[auth]\nmode = 'proxy'\ntrustedProxy = ['127.0.0.1/32']",
            &env,
            "public mode cannot be combined with auth.mode=proxy",
        );
    }

    #[test]
    fn public_mode_refuses_object_storage() {
        let mut env = object_environment();
        env.shift_remove("PLAINBASE_STORAGE_BACKEND");
        assert_public_mode_refusal(
            "public = true\n[storage]\nbackend = 'object'",
            &env,
            "public mode cannot be combined with storage.backend=object",
        );
    }

    #[test]
    fn public_mode_refuses_enabled_git_before_checking_primary_history() {
        assert_public_mode_refusal(
            "public = true\n[git]\nenabled = true",
            &IndexMap::new(),
            "public mode cannot be combined with git.enabled=true",
        );
    }

    fn assert_roots_refusal(operator: &str, managed: &str, expected: &str) {
        let error = decode_sources(operator, managed, &IndexMap::new()).unwrap_err();
        assert_eq!(error.to_string(), expected);
    }

    #[test]
    fn full_decode_keeps_operator_and_managed_root_order_policy_and_provenance() {
        let operator = r#"
contentDir = "./fallback"
host = "localhost"
port = 8_081
maxWriteBodyBytes = 8192
[git]
authorName = "Operator"
[theme]
light = "sand.css"
[auth.agentDirectCommit.roots]
zebra = ["z/**"]
docs = ["docs/**"]
zulu = ["a/**"]
[roots.zulu]
path = "/trees/zulu"
history = " natıve "
includes = []
[roots.docs]
path = "./collections/../docs"
backend = " LoCaL "
displayName = "  Local Guides  "
editable = false
includes = ["Cafe\u0301/**", "other/**"]
excludes = [".plainbase/**", "**/drafts/**"]
discussionsEnabled = false
[roots.docs.folderLabels]
"z.v1/Cafe\u0301" = "  Café  "
"a.v1" = "First alphabetically"
"a" = "Distinct literal key"
"z.v1" = "Also a literal key"
"#;
        let managed = "[roots.zebra]\npath = './trees/zebra'\n[roots.beta]\npath = '/trees/beta'";
        let DecodedConfiguration { config, provenance } =
            decode_sources(operator, managed, &IndexMap::new()).unwrap();
        assert_eq!(config.content_dir, Path::new("/invocation/fallback"));
        assert_eq!(config.content_dir_source, ConfigSource::File);
        assert_eq!(config.data_dir, Path::new("/invocation/state"));
        assert_eq!(config.host, "localhost");
        assert_eq!(config.port, 8081);
        assert_eq!(config.max_write_body_bytes, 8192);
        assert_eq!(
            config.max_asset_bytes,
            PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES
        );
        assert_eq!(config.git.author_name, "Operator");
        assert_eq!(config.storage.backend, StorageBackend::Local);
        assert!(config.theme.selection.light.is_some());
        assert_eq!(config.roots.origin, RootsOrigin::Explicit);
        assert!(config.roots.primary_declared);
        let managed_names: Vec<_> = config.roots.managed.iter().map(RootName::value).collect();
        assert_eq!(managed_names, ["zebra", "beta"]);
        let roots: Vec<_> = config
            .roots
            .list()
            .iter()
            .map(|root| root.name.value())
            .collect();
        assert_eq!(roots, ["zulu", "docs", "zebra", "beta"]);
        let zulu = &config.roots.list()[0];
        assert_eq!(zulu.history, HistoryMode::Native);
        assert_eq!(zulu.includes.as_deref(), Some([].as_slice()));
        assert!(!zulu.editable);
        assert!(zulu.discussions_enabled);
        let docs = config.roots.primary();
        assert_eq!(docs.local_path(), Some(Path::new("/invocation/docs")));
        assert!(!docs.editable);
        assert_eq!(docs.history, HistoryMode::Auto);
        assert!(!docs.discussions_enabled);
        assert_eq!(docs.display_name.as_deref(), Some("Local Guides"));
        assert_eq!(docs.includes.as_deref().unwrap(), ["Café/**", "other/**"]);
        assert_eq!(docs.excludes, [".plainbase/**", "**/drafts/**"]);
        let labels: Vec<_> = docs
            .folder_labels
            .iter()
            .map(|(path, label)| (path.as_str(), label.as_str()))
            .collect();
        assert_eq!(
            labels,
            [
                ("z.v1/Café", "Café"),
                ("a.v1", "First alphabetically"),
                ("a", "Distinct literal key"),
                ("z.v1", "Also a literal key"),
            ]
        );
        assert_eq!(config.auth.agent_direct_commit_globs, ["docs/**"]);
        let policies: Vec<_> = config
            .auth
            .agent_direct_commit_globs_by_root
            .iter()
            .map(|(root, globs)| (root.value(), globs[0].as_str()))
            .collect();
        assert_eq!(policies, [("zebra", "z/**"), ("zulu", "a/**")]);

        let ranks: Vec<_> = provenance
            .roots()
            .iter()
            .map(|root| {
                (
                    root.name.value(),
                    root.rank,
                    root.source,
                    root.declared_primary,
                )
            })
            .collect();
        assert_eq!(
            ranks,
            [
                ("zulu", 0, InputSource::OperatorFile, false),
                ("docs", 1, InputSource::OperatorFile, true),
                ("zebra", 2, InputSource::ManagedFile, false),
                ("beta", 3, InputSource::ManagedFile, false),
            ]
        );
        let paths: Vec<_> = provenance
            .records()
            .iter()
            .filter_map(|record| match record.input() {
                ConfigInput::RootLeaf(leaf) if leaf.root_field == RootField::Path => Some((
                    leaf.root.value(),
                    record.source(),
                    record.path_base(),
                    record.value(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            paths,
            [
                (
                    "zulu",
                    InputSource::OperatorFile,
                    &InputPathBase::None,
                    &InputValue::Text("/trees/zulu".to_owned())
                ),
                (
                    "docs",
                    InputSource::OperatorFile,
                    &InputPathBase::OriginalCwd,
                    &InputValue::Text("/invocation/docs".to_owned())
                ),
                (
                    "zebra",
                    InputSource::ManagedFile,
                    &InputPathBase::OriginalCwd,
                    &InputValue::Text("/invocation/trees/zebra".to_owned())
                ),
                (
                    "beta",
                    InputSource::ManagedFile,
                    &InputPathBase::None,
                    &InputValue::Text("/trees/beta".to_owned())
                ),
            ]
        );
        let policy_records: Vec<_> = provenance
            .records()
            .iter()
            .filter_map(|record| match record.input() {
                ConfigInput::RootPolicy(policy) => {
                    Some((policy.root.value(), record.source(), record.value()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            policy_records,
            [
                (
                    "zulu",
                    InputSource::OperatorFile,
                    &InputValue::TextList(vec!["a/**".to_owned()])
                ),
                (
                    "docs",
                    InputSource::OperatorFile,
                    &InputValue::TextList(vec!["docs/**".to_owned()])
                ),
                (
                    "zebra",
                    InputSource::OperatorFile,
                    &InputValue::TextList(vec!["z/**".to_owned()])
                ),
            ]
        );
        assert_eq!(
            record(&provenance, Setting::AgentDirectCommitGlobs).value(),
            &InputValue::TextList(vec![])
        );
        assert_eq!(
            record(&provenance, Setting::AgentDirectCommitGlobs).source(),
            InputSource::Default
        );
    }

    #[test]
    fn candidate_roots_get_candidate_provenance_after_synthesized_primary() {
        let operator = parse("contentDir = 'primary'").unwrap();
        let managed =
            TomlTree::parse(Path::new("candidate.toml"), b"[roots.zebra]\npath = 'z'").unwrap();
        let sources = ConfigSources {
            managed_source: InputSource::CandidateRoots,
            ..ConfigSources::new(operator, managed)
        };
        let env = IndexMap::from([("HOME".to_owned(), "/home/operator".to_owned())]);
        let decoded = ConfigDecoder::decode(&env, &sources, Path::new("/invocation")).unwrap();
        let config = decoded.config;
        assert_eq!(config.roots.origin, RootsOrigin::Explicit);
        assert!(!config.roots.primary_declared);
        assert_eq!(
            config.roots.primary().local_path(),
            Some(Path::new("/invocation/primary"))
        );
        assert_eq!(config.data_dir, Path::new("/home/operator/.plainbase"));
        let provenance = decoded.provenance;
        assert_eq!(provenance.roots()[0].source, InputSource::Default);
        assert_eq!(provenance.roots()[1].source, InputSource::CandidateRoots);
        let mut paths = provenance
            .records()
            .iter()
            .filter(|record| {
                matches!(record.input(), ConfigInput::RootLeaf(leaf) if leaf.root_field == RootField::Path)
            });
        let primary = paths.next().unwrap();
        assert_eq!(
            primary.path_base(),
            &InputPathBase::Derived(ConfigInput::Setting(Setting::ContentDir))
        );
        assert_eq!(paths.next().unwrap().source(), InputSource::CandidateRoots);
        assert!(paths.next().is_none());
    }

    #[test]
    fn empty_managed_table_is_equivalent_to_no_managed_roots() {
        let env = IndexMap::new();
        let absent = decode_sources("", "", &env).unwrap().config;
        let empty = decode_sources("", "[roots]", &env).unwrap().config;
        assert_eq!(absent, empty);
        assert_eq!(empty.roots.origin, RootsOrigin::Synthesized);
        assert_eq!(
            empty.roots.primary().local_path(),
            Some(Path::new("/invocation/content"))
        );
        assert_eq!(empty.auth, AuthConfig::default());
    }

    #[test]
    fn full_decode_assembles_auth_and_keeps_ordered_mcp_hosts_and_environment_origins() {
        let env = IndexMap::from([
            ("PLAINBASE_AUTH_MODE".to_owned(), " Proxy ".to_owned()),
            (
                "PLAINBASE_PROXY_SECRET".to_owned(),
                "test-secret".to_owned(),
            ),
            (
                "PLAINBASE_MCP_ALLOWED_ORIGINS".to_owned(),
                " https://b.test , ,https://a.test,https://b.test ".to_owned(),
            ),
        ]);
        let decoded = decode_sources(
            r#"
[auth]
mode = 42
trustedProxy = ["10.0.0.0/8", "::1/128"]
insecureHttp = true
proxySecret = false
proxyIdentityHeader = "\u001CX-Plainbase-User\u001F"
mcpAllowedHosts = ["b.test", "a.test", "b.test"]
mcpAllowedOrigins = ["https://file.test", "https://other-file.test"]
[auth.agentDirectCommit]
globs = ["second/**", "first/**"]
"#,
            "",
            &env,
        )
        .unwrap();
        let auth = decoded.config.auth;
        assert_eq!(auth.mcp_allowed_hosts, ["b.test", "a.test", "b.test"]);
        assert_eq!(
            auth.mcp_allowed_origins,
            ["https://b.test", "https://a.test", "https://b.test"]
        );
        assert_eq!(auth.mode, AuthMode::Proxy);
        assert_eq!(auth.trusted_proxy_cidrs, ["10.0.0.0/8", "::1/128"]);
        assert!(auth.insecure_http);
        assert_eq!(auth.agent_direct_commit_globs, ["second/**", "first/**"]);
        assert_eq!(auth.proxy_secret.as_deref(), Some("test-secret"));
        assert_eq!(auth.proxy_identity_header, "X-Plainbase-User");
        let provenance = decoded.provenance;
        assert_eq!(
            record(&provenance, Setting::ProxySecret).value(),
            &InputValue::Presence(true)
        );
        assert_eq!(
            record(&provenance, Setting::McpAllowedHosts).source(),
            InputSource::OperatorFile
        );
        assert_eq!(
            record(&provenance, Setting::McpAllowedOrigins).source(),
            InputSource::Environment
        );
    }

    #[test]
    fn auth_reports_the_first_invalid_field_in_decoder_read_order() {
        let operator = "\
auth.mode = 'unknown'
auth.trustedProxy = ['invalid-cidr']
auth.agentDirectCommit.globs = ['pages/../*']
auth.agentDirectCommit.roots.extra = ['**']
auth.proxySecret = false
auth.proxyIdentityHeader = 1
auth.mcpAllowedHosts = 'wrong'
auth.mcpAllowedOrigins = []";
        assert_roots_refusal(
            operator,
            "",
            "Unknown auth.mode 'unknown' - legal values: off, builtin, proxy",
        );
        let operator = operator.replace("'unknown'", "'off'");
        assert_roots_refusal(
            &operator,
            "",
            "PLAINBASE_TRUSTED_PROXY contains an unparseable CIDR: 'invalid-cidr' (expected a.b.c.d/n or IPv6/n)",
        );
        let operator = operator.replace("['invalid-cidr']", "[]");
        assert_roots_refusal(
            &operator,
            "",
            "agentDirectCommit glob must not contain a '.' or '..' segment: 'pages/../*'",
        );
        let operator = operator.replace("['pages/../*']", "[]");
        assert_roots_refusal(
            &operator,
            "",
            "auth.agentDirectCommit.roots.extra names no configured root (declared roots: docs). A direct-commit glob for a root that does not exist authorizes nothing - fix the name, or remove the entry.",
        );
        let operator = operator.replace(
            "auth.agentDirectCommit.roots.extra = ['**']",
            "auth.agentDirectCommit.roots = {}",
        );
        assert_roots_refusal(
            &operator,
            "",
            "plainbase.toml: 5: auth.proxySecret has type BOOLEAN rather than STRING",
        );
        let operator = operator.replace("proxySecret = false", "proxySecret = 'file-secret'");
        assert_roots_refusal(
            &operator,
            "",
            "plainbase.toml: 6: auth.proxyIdentityHeader has type INTEGER rather than STRING",
        );
        let operator = operator.replace(
            "proxyIdentityHeader = 1",
            r#"proxyIdentityHeader = "\u001C ""#,
        );
        let operator = operator.replace("mcpAllowedOrigins = []", "mcpAllowedOrigins = [false]");
        assert_roots_refusal(
            &operator,
            "",
            "plainbase.toml: 7: auth.mcpAllowedHosts has type STRING rather than LIST",
        );
        let operator = operator.replace("mcpAllowedHosts = 'wrong'", "mcpAllowedHosts = []");
        assert_roots_refusal(
            &operator,
            "",
            "plainbase.toml: 8: auth.mcpAllowedOrigins has type list of BOOLEAN rather than list of STRING",
        );
        let operator = operator.replace("mcpAllowedOrigins = [false]", "mcpAllowedOrigins = []");
        let decoded = decode_sources(&operator, "", &IndexMap::new()).unwrap();
        assert_eq!(
            decoded.config.auth.proxy_identity_header,
            PlainbaseConfig::DEFAULT_PROXY_IDENTITY_HEADER
        );
        assert_eq!(
            decoded.config.auth.proxy_secret.as_deref(),
            Some("file-secret")
        );
    }

    #[test]
    fn primary_globs_eagerly_read_both_file_lists_before_resolving_conflicts() {
        let env = IndexMap::from([(
            "PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS".to_owned(),
            "".to_owned(),
        )]);
        let error = decode_sources(
            "auth.agentDirectCommit.globs = false\nauth.agentDirectCommit.roots.docs = 3",
            "",
            &env,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "plainbase.toml: 1: auth.agentDirectCommit.globs has type BOOLEAN rather than LIST"
        );
        let error = decode_sources(
            "auth.agentDirectCommit.globs = []\nauth.agentDirectCommit.roots.docs = 3",
            "",
            &env,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "plainbase.toml: 2: auth.agentDirectCommit.roots.docs has type INTEGER rather than LIST"
        );
        let operator = "auth.agentDirectCommit.globs = []\nauth.agentDirectCommit.roots.docs = []";
        let error = decode_sources(operator, "", &env).unwrap_err();
        assert!(matches!(
            error,
            DecoderInputError::PrimaryGlobEnvironmentConflict
        ));
        assert_eq!(
            error.to_string(),
            "auth.agentDirectCommit.roots.docs and PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS both declare \
             the primary root's direct-commit globs. Declare the primary root's list ONCE - Plainbase \
             will not guess which of the two you meant, and neither unioning them (which would widen what an \
             agent may commit unreviewed) nor picking a winner (which would drop the other) is safe on an authorization surface."
        );
        assert_roots_refusal(
            operator,
            "",
            "auth.agentDirectCommit.globs and auth.agentDirectCommit.roots.docs both declare the primary \
             root's direct-commit globs. Declare the primary root's list ONCE (see the note on the roots block).",
        );
        let decoded =
            decode_sources("auth.agentDirectCommit.globs = ['file/**']", "", &env).unwrap();
        assert!(decoded.config.auth.agent_direct_commit_globs.is_empty());
        assert_eq!(
            record(&decoded.provenance, Setting::AgentDirectCommitGlobs).source(),
            InputSource::Environment
        );
    }

    #[test]
    fn direct_commit_root_policies_refuse_bad_tables_names_and_patterns() {
        assert_roots_refusal(
            "auth.agentDirectCommit.roots = false",
            "",
            "plainbase.toml: 1: auth.agentDirectCommit.roots has type BOOLEAN rather than OBJECT",
        );
        assert_roots_refusal(
            "auth.agentDirectCommit.roots.Bad = []",
            "",
            "auth.agentDirectCommit.roots.Bad is not a valid root name (a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)*, 2-32 chars)",
        );
        assert_roots_refusal(
            "auth.agentDirectCommit.roots.extra = []\n[roots.zebra]\npath = 'z'\n[roots.docs]\npath = 'd'",
            "[roots.beta]\npath = 'b'",
            "auth.agentDirectCommit.roots.extra names no configured root (declared roots: zebra, docs, beta). A direct-commit glob for a root that does not exist authorizes nothing - fix the name, or remove the entry.",
        );
        assert_roots_refusal(
            "auth.agentDirectCommit.roots.extra = [1]\n[roots.docs]\npath = 'd'\n[roots.extra]\npath = 'e'",
            "",
            "plainbase.toml: 1: auth.agentDirectCommit.roots.extra has type list of INTEGER rather than list of STRING",
        );
        assert_roots_refusal(
            "auth.agentDirectCommit.roots.extra = ['pages/../*']\n[roots.docs]\npath = 'd'\n[roots.extra]\npath = 'e'",
            "",
            "agentDirectCommit glob must not contain a '.' or '..' segment: 'pages/../*'",
        );
    }

    #[test]
    fn managed_roots_refuse_reserved_docs_with_the_toml_message() {
        let expected = "roots.toml must not declare 'docs': primary's directory comes from CONTENT_DIR, or \
                        from a [roots] block you wrote yourself in plainbase.toml. `plainbase root` never manages docs.";
        let error = decode_sources(
            "",
            "[roots.docs]\npath = '/managed-primary'",
            &IndexMap::new(),
        )
        .unwrap_err();
        assert!(matches!(error, DecoderInputError::ManagedPrimary));
        assert_eq!(error.to_string(), expected);
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'",
            "[roots.docs]\npath = 'm'",
            expected,
        );
    }

    #[test]
    fn roots_refuse_missing_primary_and_overlapping_declarations_in_order() {
        assert_roots_refusal(
            "[roots]",
            "[roots.docs]\npath = 'd'",
            "[roots] must declare a root named 'docs' (the required, reserved primary): [roots.docs] with path = ...",
        );
        assert_roots_refusal(
            "[roots.zebra]\npath = 'z'\n[roots.docs]\npath = 'd'\n[roots.amber]\npath = 'a'",
            "[roots.amber]\npath = 'a2'\n[roots.zebra]\npath = 'z2'",
            "root(s) zebra, amber are declared BOTH in plainbase.toml and in roots.toml. Declare each root ONCE - \
             Plainbase will not guess which declaration you meant, and merging them field-wise could silently take \
             `editable` from one file and `path` from the other. Remove the duplicate from plainbase.toml, or run \
             `plainbase root remove <name>`.",
        );
    }

    #[test]
    fn object_storage_synthesizes_primary_and_refuses_explicit_topology() {
        let env = object_environment();
        let decoded = decode_sources("", "[roots]", &env).unwrap();
        assert_eq!(decoded.config.roots.origin, RootsOrigin::Synthesized);
        assert_eq!(
            decoded.config.roots.primary().backend,
            RootBackend::Object {
                bucket: "docs".to_owned(),
                prefix: String::new()
            }
        );
        let object_error = "[roots] cannot be combined with storage.backend=object in this release: the bucket is the primary root's content \
             authority and a roots block cannot describe it - remove the roots block to keep the object deployment";
        assert_eq!(
            decode_sources("[roots]", "", &env).unwrap_err().to_string(),
            object_error
        );
        assert_eq!(
            decode_sources("", "[roots.extra]\npath = 'e'", &env)
                .unwrap_err()
                .to_string(),
            object_error
        );
        assert_eq!(
            decode_sources("", "[roots.extra]", &env)
                .unwrap_err()
                .to_string(),
            "roots.extra.path is required and must be a non-blank directory path"
        );
    }

    #[test]
    fn root_block_and_leaves_refuse_wrong_toml_types_with_full_keys() {
        assert_roots_refusal(
            "roots = false",
            "roots = 3",
            "plainbase.toml: 1: roots has type BOOLEAN rather than OBJECT",
        );
        assert_roots_refusal(
            "",
            "roots = 3",
            "roots.toml: 1: roots has type INTEGER rather than OBJECT",
        );
        assert_roots_refusal(
            "roots.docs = 3",
            "",
            "roots.docs must be a block: [roots.docs] with path = ... (found INTEGER rather than OBJECT)",
        );
        assert_roots_refusal(
            "[roots.docs]\nbackend = false",
            "",
            "plainbase.toml: 2: roots.docs.backend has type BOOLEAN rather than STRING",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 9",
            "",
            "plainbase.toml: 2: roots.docs.path has type INTEGER rather than STRING",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'\neditable = 'maybe'",
            "",
            "plainbase.toml: 3: roots.docs.editable has type STRING rather than BOOLEAN",
        );
        assert_roots_refusal(
            "",
            "[roots.extra]\npath = 'e'\nhistory = 1979-05-27",
            "roots.toml: 3: roots.extra.history has type DATETIME rather than STRING",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'\ndisplayName = 1.0",
            "",
            "plainbase.toml: 3: roots.docs.displayName has type FLOAT rather than STRING",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'\nincludes = { 0 = '**' }",
            "",
            "plainbase.toml: 3: roots.docs.includes has type OBJECT rather than LIST",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'\nexcludes = [1]",
            "",
            "plainbase.toml: 3: roots.docs.excludes has type list of INTEGER rather than list of STRING",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'\nfolderLabels = []",
            "",
            "plainbase.toml: 3: roots.docs.folderLabels has type LIST rather than OBJECT",
        );
        assert_roots_refusal(
            "",
            "[roots.extra]\npath = 'e'\ndiscussionsEnabled = 0",
            "roots.toml: 3: roots.extra.discussionsEnabled has type INTEGER rather than BOOLEAN",
        );
    }

    #[test]
    fn roots_refuse_ambiguous_invalid_and_reserved_names_before_their_fields() {
        assert_roots_refusal(
            "roots.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa = false",
            "",
            "roots.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa: a root name may not look like a page id (a 32-hex or UUID string) - it would be ambiguous with a bare /p/{id} permalink. Rename this root.",
        );
        assert_roots_refusal(
            "roots.Bad = false",
            "",
            "roots.Bad is not a valid root name (a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)*, 2-32 chars)",
        );
        assert_roots_refusal(
            "",
            "roots.mcp = false",
            "roots.mcp: 'mcp' is a reserved segment - Plainbase owns that top-level URL, or expects to. \
             Rename this root by editing the file that declares it (plainbase.toml, or DATA_DIR/roots.toml); \
             plainbase root remove cannot run while the config is refused.",
        );
    }

    #[test]
    fn roots_refuse_bad_backend_path_history_and_display_name() {
        assert_roots_refusal(
            "[roots.docs]\nbackend = ' object '",
            "",
            "Unknown roots.docs.backend 'object' - the only legal value in this release is local (object-backed roots are a recorded v1 scope cut)",
        );
        assert_roots_refusal(
            "[roots.docs]",
            "",
            "roots.docs.path is required and must be a non-blank directory path",
        );
        assert_roots_refusal(
            r#"roots.docs = { path = "\u001C" }"#,
            "",
            "roots.docs.path is required and must be a non-blank directory path",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'\nhistory = ' invalid '",
            "",
            "Unknown roots.docs.history 'invalid' - legal values: off, auto, native",
        );
        assert_roots_refusal(
            "",
            "[roots.extra]\npath = 'e'\nhistory = 'aUtO'",
            "roots.extra.history = auto is not allowed on an extra root: auto detects a repository and may create \
             one, which Plainbase will not do in a tree it does not own. Use `native` to claim an existing \
             repository at that path (Plainbase then refuses to start if it is a linked worktree, a submodule, \
             or somebody else's checkout), or `off` for no history.",
        );
        assert_roots_refusal(
            r#"roots.docs = { path = "nul\u0000path", editable = 'maybe' }"#,
            "",
            "path contains a NUL character: nul\0path",
        );
        assert_roots_refusal(
            r#"roots.docs = { path = 'd', displayName = " \u0085 " }"#,
            "",
            "roots.docs.displayName may not contain ISO control characters",
        );
        assert_roots_refusal(
            "[roots.docs]\npath = 'd'\ndisplayName = '　 '",
            "",
            "roots.docs.displayName must not be blank",
        );
    }

    #[test]
    fn primary_history_and_git_enabled_must_agree() {
        assert_roots_refusal(
            "git.enabled = false\n[roots.docs]\npath = 'd'\nhistory = 'native'",
            "",
            "roots.docs.history = native and git.enabled = false contradict each other: one claims primary's git \
             repository, the other turns git off. Set exactly one of them.",
        );
        assert_roots_refusal(
            "git.enabled = true\n[roots.docs]\npath = 'd'\nhistory = 'off'",
            "",
            "roots.docs.history = off and git.enabled = true contradict each other: one turns primary's history off, \
             the other forces it on. Set exactly one of them.",
        );
    }

    #[test]
    fn root_globs_refuse_each_invalid_shape_with_the_original_pattern_and_index() {
        assert_roots_refusal(
            "roots.docs = { path = 'd', includes = ['**', ''] }",
            "",
            "roots.docs.includes[1] must not contain an empty pattern",
        );
        assert_roots_refusal(
            r#"roots.docs = { path = 'd', excludes = ['drafts\*'] }"#,
            "",
            r#"roots.docs.excludes[0] must use / separators and may not contain backslashes: 'drafts\*'"#,
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', includes = ['/drafts'] }",
            "",
            "roots.docs.includes[0] must be relative and may not start or end with '/': '/drafts'",
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', excludes = ['drafts/'] }",
            "",
            "roots.docs.excludes[0] must be relative and may not start or end with '/': 'drafts/'",
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', includes = ['.plaınbase/../**'] }",
            "",
            "roots.docs.includes[0] may not expose the reserved .plainbase directory: '.plaınbase/../**'",
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', excludes = ['drafts/../**'] }",
            "",
            "roots.docs.excludes[0] may not contain a '..' path segment: 'drafts/../**'",
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', includes = ['drafts/[a'] }",
            "",
            "roots.docs.includes[0] is not a valid glob: 'drafts/[a'",
        );
    }

    #[test]
    fn folder_labels_refuse_bad_paths_types_values_and_normalized_collisions() {
        assert_roots_refusal(
            "roots.docs = { path = 'd', folderLabels = { '/a' = 3 } }",
            "",
            "roots.docs.folderLabels./a must be a non-empty relative folder path using / separators: '/a'",
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', folderLabels = { 'a*' = 3 } }",
            "",
            "roots.docs.folderLabels.a* is an exact folder path and may not contain glob metacharacters: 'a*'",
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', folderLabels = { 'a//b' = 'x' } }",
            "",
            "roots.docs.folderLabels.a//b is not a valid relative folder path: 'a//b'",
        );
        assert_roots_refusal(
            "roots.docs = { path = 'd', folderLabels = { 'z.v1' = 3, a = ' ' } }",
            "",
            "roots.docs.folderLabels.z.v1 must be a string (found INTEGER rather than STRING)",
        );
        assert_roots_refusal(
            r#"roots.docs = { path = 'd', folderLabels = { a = "\u007F" } }"#,
            "",
            "roots.docs.folderLabels.a may not contain ISO control characters",
        );
        assert_roots_refusal(
            r#"roots.docs = { path = 'd', folderLabels = { "Caf\u00E9" = 'x', "Cafe\u0301" = 'y', later = ' ' } }"#,
            "",
            "roots.docs.folderLabels.later must not be blank",
        );
        assert_roots_refusal(
            r#"roots.docs = { path = 'd', folderLabels = { "Caf\u00E9" = 'x', "Cafe\u0301" = 'y' } }"#,
            "",
            "roots.docs.folderLabels contains duplicate paths after NFC normalization",
        );
    }

    fn decode_theme(toml: &str) -> ThemeConfig {
        let tree = parse(toml).unwrap();
        let env = IndexMap::new();
        let mut inputs = DecoderInputs::new(&env, &tree, Path::new("/invocation"));
        parse_theme(&mut inputs, &[]).unwrap()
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
    fn theme_selection_matches_recorded_oracle() {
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
                panic!("{id}: expected an oracle theme result");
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
            let config =
                parse_theme(&mut inputs, &[]).unwrap_or_else(|error| panic!("{id}: {error}"));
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
                            // The recording calls 2024.10 NUMBER. TOML parses it as a float.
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
    fn object_storage_rejects_separator_only_credentials() {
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
    fn lenient_integer_spellings_in_quotes_are_toml_strings() -> Result<(), TomlParseError> {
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
    fn typed_getters_match_every_recorded_getter_row() -> Result<(), TomlParseError> {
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
    fn input_selection_matches_recorded_shadowing_and_error_precedence() {
        let (mut checked, mut nul_paths) = (0, 0);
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
                    } else if error.class.ends_with("InvalidPathException") {
                        // The recording words a NUL path in JVM text; Plainbase uses its own words around the
                        // same input.
                        nul_paths += 1;
                        let (_, input) = error.message.split_once(": ").unwrap();
                        format!("path contains a NUL character: {input}")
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
        assert_eq!((checked, nul_paths), (15, 1));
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
        assert_eq!(provenance.records().len(), 31 + 9);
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
    fn endpoint_projection_keeps_only_plain_service_origins() {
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
