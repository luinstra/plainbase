//! Records which input supplied each configuration value, without retaining secret values.

use std::fmt;
use std::path::{Path, PathBuf};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::root::RootName;

use crate::{ConfigInput, InputSensitivity, PlainbaseConfig, ThemeRejectionReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputSource {
    Environment,
    OperatorFile,
    ManagedFile,
    CandidateRoots,
    Default,
}

impl InputSource {
    pub const ENTRIES: [Self; 5] = [
        Self::Environment,
        Self::OperatorFile,
        Self::ManagedFile,
        Self::CandidateRoots,
        Self::Default,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Environment => "ENVIRONMENT",
            Self::OperatorFile => "OPERATOR_FILE",
            Self::ManagedFile => "MANAGED_FILE",
            Self::CandidateRoots => "CANDIDATE_ROOTS",
            Self::Default => "DEFAULT",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IgnoredInputReason {
    ObjectStorage,
    DeclaredPrimary,
    LocalStorage,
    NonProxyAuth,
    HistoryDisabled,
}

impl IgnoredInputReason {
    pub const ENTRIES: [Self; 5] = [
        Self::ObjectStorage,
        Self::DeclaredPrimary,
        Self::LocalStorage,
        Self::NonProxyAuth,
        Self::HistoryDisabled,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::ObjectStorage => "OBJECT_STORAGE",
            Self::DeclaredPrimary => "DECLARED_PRIMARY",
            Self::LocalStorage => "LOCAL_STORAGE",
            Self::NonProxyAuth => "NON_PROXY_AUTH",
            Self::HistoryDisabled => "HISTORY_DISABLED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputVerification {
    EnvironmentOnly,
    ResolvedUnverifiedExternalDependencies,
}

impl InputVerification {
    pub const ENTRIES: [Self; 2] = [
        Self::EnvironmentOnly,
        Self::ResolvedUnverifiedExternalDependencies,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::EnvironmentOnly => "ENVIRONMENT_ONLY",
            Self::ResolvedUnverifiedExternalDependencies => {
                "RESOLVED_UNVERIFIED_EXTERNAL_DEPENDENCIES"
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InputPathBase {
    None,
    OriginalCwd,
    DataDir,
    Derived(ConfigInput),
}

/// Only explicitly nonsecret projections belong here. Secrets have no raw-value slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputValue {
    Text(String),
    Integer(i64),
    Bool(bool),
    Presence(bool),
    ServiceOrigin(String),
    WithheldSensitiveEndpoint(bool),
    ThemeRejection {
        reason: ThemeRejectionReason,
        value_type: Option<String>,
    },
    Absent,
    /// Equality compares the values as an ordered list.
    TextList(Vec<String>),
    /// Equality compares the values as a map, ignoring order, as `IndexMap` equality does.
    // Iteration keeps insertion order.
    Labels(IndexMap<String, String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigInputRecord {
    input: ConfigInput,
    source: InputSource,
    value: InputValue,
    path_base: InputPathBase,
    ignored_reason: Option<IgnoredInputReason>,
}

impl ConfigInputRecord {
    /// Refuses a raw value for a secret or endpoint input.
    // When loading for a command, the config loader prints a construction error as "<command>: <message>".
    pub fn new(
        input: ConfigInput,
        source: InputSource,
        value: InputValue,
        path_base: InputPathBase,
        ignored_reason: Option<IgnoredInputReason>,
    ) -> Result<Self, ConfigInputRecordError> {
        match input.sensitivity() {
            InputSensitivity::Secret if !matches!(value, InputValue::Presence(_)) => {
                return Err(ConfigInputRecordError::SecretValue);
            }
            InputSensitivity::Endpoint
                if !matches!(
                    value,
                    InputValue::Presence(_)
                        | InputValue::ServiceOrigin(_)
                        | InputValue::WithheldSensitiveEndpoint(_)
                ) =>
            {
                return Err(ConfigInputRecordError::EndpointValue);
            }
            _ => {}
        }
        Ok(Self {
            input,
            source,
            value,
            path_base,
            ignored_reason,
        })
    }

    pub fn input(&self) -> &ConfigInput {
        &self.input
    }

    pub fn source(&self) -> InputSource {
        self.source
    }

    pub fn value(&self) -> &InputValue {
        &self.value
    }

    pub fn path_base(&self) -> &InputPathBase {
        &self.path_base
    }

    pub fn ignored_reason(&self) -> Option<IgnoredInputReason> {
        self.ignored_reason
    }

    pub fn contributing(&self) -> bool {
        self.ignored_reason.is_none()
    }
}

/// A raw value refused for a secret or endpoint input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ConfigInputRecordError {
    /// A secret input records only its presence.
    #[error("a secret input records only its presence")]
    SecretValue,
    /// An endpoint input records its presence, a plain service origin or a withheld marker.
    #[error(
        "an endpoint input records only its presence, a plain service origin or a withheld marker"
    )]
    EndpointValue,
}

/// The fields stay private so the snapshot is read-only: the required environment names are derived from the
/// records once, at construction.
// Provenance has identity semantics only, so do not derive value equality here.
#[derive(Debug)]
pub struct ConfigInputProvenance {
    records: Vec<ConfigInputRecord>,
    verification: InputVerification,
    invocation_cwd: PathBuf,
    path_mode: String,
    roots: Vec<ConfigRootProvenance>,
    required_environment_names: IndexSet<&'static str>,
}

impl ConfigInputProvenance {
    pub fn new(
        records: Vec<ConfigInputRecord>,
        verification: InputVerification,
        invocation_cwd: PathBuf,
        path_mode: String,
        roots: Vec<ConfigRootProvenance>,
    ) -> Self {
        // Names keep the order of their first contributing record.
        let required_environment_names = records
            .iter()
            .filter(|record| record.contributing() && record.source == InputSource::Environment)
            .filter_map(|record| match record.input {
                ConfigInput::Setting(setting) => setting.env_name(),
                ConfigInput::RootLeaf(_) | ConfigInput::RootPolicy(_) => None,
            })
            .collect();
        Self {
            records,
            verification,
            invocation_cwd,
            path_mode,
            roots,
            required_environment_names,
        }
    }

    pub fn records(&self) -> &[ConfigInputRecord] {
        &self.records
    }

    pub fn verification(&self) -> InputVerification {
        self.verification
    }

    pub fn invocation_cwd(&self) -> &Path {
        &self.invocation_cwd
    }

    pub fn path_mode(&self) -> &str {
        &self.path_mode
    }

    pub fn roots(&self) -> &[ConfigRootProvenance] {
        &self.roots
    }

    pub fn required_environment_names(&self) -> &IndexSet<&'static str> {
        &self.required_environment_names
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConfigRootProvenance {
    pub name: RootName,
    pub rank: i32,
    pub source: InputSource,
    pub declared_primary: bool,
}

// A decoded configuration has identity semantics only, so do not derive value equality here.
pub struct DecodedConfiguration {
    pub config: PlainbaseConfig,
    pub provenance: ConfigInputProvenance,
}

// Debug names only the provenance: the config holds secrets such as the proxy secret and the S3 keys.
impl fmt::Debug for DecodedConfiguration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecodedConfiguration")
            .field("provenance", &self.provenance)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config_value_policy::fixture::rows;
    use crate::{RootField, RootLeaf, RootPolicy, Setting};

    /// The oracle's `input`: a setting by its id, else a root policy or root leaf id.
    fn input(id: &str) -> ConfigInput {
        if let Some(setting) = Setting::ENTRIES.iter().find(|setting| setting.id() == id) {
            return ConfigInput::Setting(*setting);
        }
        if let Some(root) = id.strip_prefix("auth.agentDirectCommit.roots.") {
            return ConfigInput::RootPolicy(RootPolicy {
                root: RootName::require(root).unwrap(),
            });
        }
        let (root, field) = id.strip_prefix("roots.").unwrap().split_once('.').unwrap();
        ConfigInput::RootLeaf(RootLeaf {
            root: RootName::require(root).unwrap(),
            root_field: RootField::ENTRIES
                .into_iter()
                .find(|f| f.path() == field)
                .unwrap(),
        })
    }

    fn value(kind: &str) -> InputValue {
        match kind {
            "Text" => InputValue::Text("text".to_owned()),
            "Integer" => InputValue::Integer(7),
            "Bool" => InputValue::Bool(true),
            "Presence" => InputValue::Presence(true),
            "ServiceOrigin" => InputValue::ServiceOrigin("https://s3.example.com".to_owned()),
            "WithheldSensitiveEndpoint" => InputValue::WithheldSensitiveEndpoint(true),
            "ThemeRejection" => InputValue::ThemeRejection {
                reason: ThemeRejectionReason::NotALeaf,
                value_type: None,
            },
            "Absent" => InputValue::Absent,
            "TextList" => InputValue::TextList(vec!["a".to_owned()]),
            "Labels" => InputValue::Labels(IndexMap::from([("a".to_owned(), "b".to_owned())])),
            other => panic!("unknown value kind {other}"),
        }
    }

    #[test]
    fn secret_and_endpoint_inputs_refuse_raw_values_like_the_oracle_dump() {
        let rows = rows("record");
        assert_eq!(rows.len(), 70);
        let mut refused = (0, 0);
        for (label, expected) in rows {
            let (id, kind) = label.split_once('|').unwrap();
            let config_input = input(id);
            // The recorded run printed one generic message for every refusal; each now names its rule.
            let expected = expected.map(|recorded| {
                if !recorded.starts_with("ERR:") {
                    recorded
                } else if config_input.sensitivity() == InputSensitivity::Secret {
                    refused.0 += 1;
                    "ERR:a secret input records only its presence".to_owned()
                } else {
                    refused.1 += 1;
                    "ERR:an endpoint input records only its presence, a plain service origin or a withheld marker"
                        .to_owned()
                }
            });
            let actual = match ConfigInputRecord::new(
                config_input,
                InputSource::Environment,
                value(kind),
                InputPathBase::None,
                None,
            ) {
                Ok(_) => "OK".to_owned(),
                Err(error) => format!("ERR:{error}"),
            };
            assert_eq!(Some(actual), expected, "{label}");
        }
        assert_eq!(refused, (18, 7));
    }

    /// Each spec is the oracle's `records`: "<input id>/<SOURCE>/<IGNORED_REASON or ->" entries joined by ','.
    #[test]
    fn required_environment_names_keep_contributing_environment_settings_in_first_order_like_the_oracle_dump()
     {
        let rows = rows("required");
        assert_eq!(rows.len(), 5);
        for (spec, expected) in rows {
            let records = spec
                .split(',')
                .filter(|entry| !entry.is_empty())
                .map(|entry| {
                    let fields: Vec<&str> = entry.split('/').collect();
                    let source = InputSource::ENTRIES
                        .into_iter()
                        .find(|s| s.name() == fields[1])
                        .unwrap();
                    let reason = IgnoredInputReason::ENTRIES
                        .into_iter()
                        .find(|r| r.name() == fields[2]);
                    assert_eq!(reason.is_none(), fields[2] == "-");
                    ConfigInputRecord::new(
                        input(fields[0]),
                        source,
                        InputValue::Presence(true),
                        InputPathBase::None,
                        reason,
                    )
                    .unwrap()
                })
                .collect();
            let provenance = ConfigInputProvenance::new(
                records,
                InputVerification::ResolvedUnverifiedExternalDependencies,
                PathBuf::from("/cwd"),
                "explicit".to_owned(),
                Vec::new(),
            );
            let names: Vec<&str> = provenance
                .required_environment_names()
                .iter()
                .copied()
                .collect();
            assert_eq!(Some(names.join(",")), expected, "{spec}");
            for record in provenance.records() {
                assert_eq!(record.contributing(), record.ignored_reason().is_none());
            }
        }
    }

    #[test]
    fn enum_names_and_declaration_order_match_the_oracle_dump() {
        let names = |entries: &[&str]| entries.join(",");
        let expected = [
            (
                "InputSource",
                names(&InputSource::ENTRIES.map(InputSource::name)),
            ),
            (
                "IgnoredInputReason",
                names(&IgnoredInputReason::ENTRIES.map(IgnoredInputReason::name)),
            ),
            (
                "InputVerification",
                names(&InputVerification::ENTRIES.map(InputVerification::name)),
            ),
        ];
        let dumped = rows("enum");
        assert_eq!(dumped.len(), expected.len());
        for (enum_name, actual) in expected {
            let row = dumped.iter().find(|(label, _)| label == enum_name).unwrap();
            assert_eq!(row.1.as_deref(), Some(actual.as_str()), "{enum_name}");
        }
    }

    #[test]
    fn labels_equality_ignores_order_and_text_list_equality_keeps_it_like_the_oracle_dump() {
        let labels = InputValue::Labels(IndexMap::from([
            ("a".to_owned(), "1".to_owned()),
            ("b".to_owned(), "2".to_owned()),
        ])) == InputValue::Labels(IndexMap::from([
            ("b".to_owned(), "2".to_owned()),
            ("a".to_owned(), "1".to_owned()),
        ]));
        let lists = InputValue::TextList(vec!["a".to_owned(), "b".to_owned()])
            == InputValue::TextList(vec!["b".to_owned(), "a".to_owned()]);
        let dumped = rows("equality");
        assert_eq!(
            dumped,
            [
                ("labels-reordered".to_owned(), Some(labels.to_string())),
                ("textlist-reordered".to_owned(), Some(lists.to_string())),
            ]
        );
        assert!(labels && !lists);
    }

    #[test]
    fn decoded_configuration_debug_names_the_provenance_and_never_the_config_secrets() {
        let mut config = PlainbaseConfig::new(
            "/content".into(),
            "/data".into(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.auth.proxy_secret = Some("unique-proxy-sentinel".to_owned());
        config.storage.access_key_id = Some("unique-access-sentinel".to_owned());
        config.storage.secret_access_key = Some("unique-secret-sentinel".to_owned());
        let secret = ConfigInputRecord::new(
            ConfigInput::Setting(Setting::ProxySecret),
            InputSource::Environment,
            InputValue::Presence(true),
            InputPathBase::None,
            None,
        )
        .unwrap();
        let decoded = DecodedConfiguration {
            config,
            provenance: ConfigInputProvenance::new(
                vec![secret],
                InputVerification::EnvironmentOnly,
                PathBuf::from("/cwd"),
                "explicit".to_owned(),
                Vec::new(),
            ),
        };
        let text = format!("{decoded:?}");
        assert!(
            text.starts_with("DecodedConfiguration { provenance: ConfigInputProvenance {"),
            "{text}"
        );
        assert!(text.contains("PLAINBASE_PROXY_SECRET"), "{text}");
        assert!(!text.contains("unique-"), "{text}");
    }
}
