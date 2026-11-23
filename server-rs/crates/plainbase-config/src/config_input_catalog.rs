//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ConfigInputCatalog.kt`.

use indexmap::IndexMap;
use plainbase_domain::root::RootName;

/// Closed vocabulary: unknown environment and HOCON keys are not dependencies.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConfigInput {
    Setting(Setting),
    RootLeaf(RootLeaf),
    RootPolicy(RootPolicy),
}

impl ConfigInput {
    pub fn id(&self) -> String {
        match self {
            Self::Setting(setting) => setting.id().to_owned(),
            Self::RootLeaf(leaf) => leaf.id(),
            Self::RootPolicy(policy) => policy.id(),
        }
    }

    pub fn category(&self) -> InputCategory {
        match self {
            Self::Setting(setting) => setting.category(),
            Self::RootLeaf(leaf) => leaf.category(),
            Self::RootPolicy(policy) => policy.category(),
        }
    }

    pub fn sensitivity(&self) -> InputSensitivity {
        match self {
            Self::Setting(setting) => setting.sensitivity(),
            Self::RootLeaf(_) | Self::RootPolicy(_) => InputSensitivity::Nonsecret,
        }
    }

    pub fn path_relevance(&self) -> InputPathRelevance {
        match self {
            Self::Setting(setting) => setting.path_relevance(),
            Self::RootLeaf(leaf) => leaf.path_relevance(),
            Self::RootPolicy(_) => InputPathRelevance::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputCategory {
    Path,
    Text,
    Integer,
    Boolean,
    List,
    Secret,
    Endpoint,
    Theme,
    Labels,
}

impl InputCategory {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Path => "PATH",
            Self::Text => "TEXT",
            Self::Integer => "INTEGER",
            Self::Boolean => "BOOLEAN",
            Self::List => "LIST",
            Self::Secret => "SECRET",
            Self::Endpoint => "ENDPOINT",
            Self::Theme => "THEME",
            Self::Labels => "LABELS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputSensitivity {
    Nonsecret,
    Secret,
    Endpoint,
}

impl InputSensitivity {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Nonsecret => "NONSECRET",
            Self::Secret => "SECRET",
            Self::Endpoint => "ENDPOINT",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InputPathRelevance {
    None,
    OriginalCwd,
    DataDir,
    Derived,
}

impl InputPathRelevance {
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::OriginalCwd => "ORIGINAL_CWD",
            Self::DataDir => "DATA_DIR",
            Self::Derived => "DERIVED",
        }
    }
}

#[derive(Debug)]
pub struct ConfigInputCatalog;

impl ConfigInputCatalog {
    pub const ROOTS_PATH: &'static str = "roots";
    pub const ROOT_POLICIES_PATH: &'static str = "auth.agentDirectCommit.roots";

    pub fn environment(env: &IndexMap<String, String>, setting: Setting) -> Option<&str> {
        setting
            .env_name()
            .and_then(|name| env.get(name))
            .map(String::as_str)
    }
}

macro_rules! settings {
    ($( $name:ident => ($env:expr, $file:expr, $category:ident, $sensitivity:ident) ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Setting { $( $name ),+ }

        impl Setting {
            pub const ENTRIES: &'static [Self] = &[$(Self::$name),+];

            pub const fn env_name(self) -> Option<&'static str> {
                match self { $( Self::$name => $env ),+ }
            }

            pub const fn file_path(self) -> Option<&'static str> {
                match self { $( Self::$name => $file ),+ }
            }

            pub const fn category(self) -> InputCategory {
                match self { $( Self::$name => InputCategory::$category ),+ }
            }

            pub const fn sensitivity(self) -> InputSensitivity {
                match self { $( Self::$name => InputSensitivity::$sensitivity ),+ }
            }
        }
    };
}

settings! {
    DataDir => (Some("DATA_DIR"), None, Path, Nonsecret),
    Home => (Some("HOME"), None, Path, Nonsecret),
    ContentDir => (Some("CONTENT_DIR"), Some("contentDir"), Path, Nonsecret),
    Host => (Some("PLAINBASE_HOST"), Some("host"), Text, Nonsecret),
    Port => (Some("PLAINBASE_PORT"), Some("port"), Integer, Nonsecret),
    MaxWriteBodyBytes => (Some("PLAINBASE_MAX_WRITE_BODY_BYTES"), Some("maxWriteBodyBytes"), Integer, Nonsecret),
    MaxAssetBytes => (Some("PLAINBASE_MAX_ASSET_BYTES"), Some("maxAssetBytes"), Integer, Nonsecret),
    GitEnabled => (Some("PLAINBASE_GIT_ENABLED"), Some("git.enabled"), Boolean, Nonsecret),
    GitAuthorName => (Some("PLAINBASE_GIT_AUTHOR_NAME"), Some("git.authorName"), Text, Nonsecret),
    GitAuthorEmail => (Some("PLAINBASE_GIT_AUTHOR_EMAIL"), Some("git.authorEmail"), Text, Nonsecret),
    AuthMode => (Some("PLAINBASE_AUTH_MODE"), Some("auth.mode"), Text, Nonsecret),
    TrustedProxy => (Some("PLAINBASE_TRUSTED_PROXY"), Some("auth.trustedProxy"), List, Nonsecret),
    InsecureHttp => (Some("PLAINBASE_INSECURE_HTTP"), Some("auth.insecureHttp"), Boolean, Nonsecret),
    ProxySecret => (Some("PLAINBASE_PROXY_SECRET"), Some("auth.proxySecret"), Secret, Secret),
    ProxyIdentityHeader => (Some("PLAINBASE_PROXY_IDENTITY_HEADER"), Some("auth.proxyIdentityHeader"), Text, Nonsecret),
    AgentDirectCommitGlobs => (Some("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS"), Some("auth.agentDirectCommit.globs"), List, Nonsecret),
    McpAllowedHosts => (Some("PLAINBASE_MCP_ALLOWED_HOSTS"), Some("auth.mcpAllowedHosts"), List, Nonsecret),
    McpAllowedOrigins => (Some("PLAINBASE_MCP_ALLOWED_ORIGINS"), Some("auth.mcpAllowedOrigins"), List, Nonsecret),
    StorageBackend => (Some("PLAINBASE_STORAGE_BACKEND"), Some("storage.backend"), Text, Nonsecret),
    S3Endpoint => (Some("PLAINBASE_S3_ENDPOINT"), Some("storage.object.endpoint"), Endpoint, Endpoint),
    S3Bucket => (Some("PLAINBASE_S3_BUCKET"), Some("storage.object.bucket"), Text, Nonsecret),
    S3Region => (Some("PLAINBASE_S3_REGION"), Some("storage.object.region"), Text, Nonsecret),
    S3Prefix => (Some("PLAINBASE_S3_PREFIX"), Some("storage.object.prefix"), Text, Nonsecret),
    S3PathStyle => (Some("PLAINBASE_S3_PATH_STYLE"), Some("storage.object.pathStyle"), Boolean, Nonsecret),
    S3PollSeconds => (Some("PLAINBASE_S3_POLL_SECONDS"), Some("storage.object.pollSeconds"), Integer, Nonsecret),
    S3AccessKeyId => (Some("PLAINBASE_S3_ACCESS_KEY_ID"), None, Secret, Secret),
    S3SecretAccessKey => (Some("PLAINBASE_S3_SECRET_ACCESS_KEY"), None, Secret, Secret),
    Theme => (None, Some("theme"), Theme, Nonsecret),
    ThemeLight => (None, Some("theme.light"), Theme, Nonsecret),
    ThemeDark => (None, Some("theme.dark"), Theme, Nonsecret),
}

impl Setting {
    pub fn id(self) -> &'static str {
        // Every Setting variant declares at least one alias as a literal in the catalog.
        self.file_path()
            .or(self.env_name())
            .expect("a setting has an alias")
    }

    pub const fn path_relevance(self) -> InputPathRelevance {
        match self {
            Self::DataDir => InputPathRelevance::Derived,
            Self::ContentDir => InputPathRelevance::OriginalCwd,
            Self::ThemeLight | Self::ThemeDark => InputPathRelevance::DataDir,
            _ => InputPathRelevance::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RootField {
    Backend,
    Path,
    Editable,
    History,
    DisplayName,
    Includes,
    Excludes,
    FolderLabels,
    DiscussionsEnabled,
}

impl RootField {
    pub const ENTRIES: [Self; 9] = [
        Self::Backend,
        Self::Path,
        Self::Editable,
        Self::History,
        Self::DisplayName,
        Self::Includes,
        Self::Excludes,
        Self::FolderLabels,
        Self::DiscussionsEnabled,
    ];

    pub const fn path(self) -> &'static str {
        match self {
            Self::Backend => "backend",
            Self::Path => "path",
            Self::Editable => "editable",
            Self::History => "history",
            Self::DisplayName => "displayName",
            Self::Includes => "includes",
            Self::Excludes => "excludes",
            Self::FolderLabels => "folderLabels",
            Self::DiscussionsEnabled => "discussionsEnabled",
        }
    }

    pub const fn category(self) -> InputCategory {
        match self {
            Self::Backend | Self::History | Self::DisplayName => InputCategory::Text,
            Self::Path => InputCategory::Path,
            Self::Editable | Self::DiscussionsEnabled => InputCategory::Boolean,
            Self::Includes | Self::Excludes => InputCategory::List,
            Self::FolderLabels => InputCategory::Labels,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootLeaf {
    pub root: RootName,
    pub root_field: RootField,
}

impl RootLeaf {
    pub fn id(&self) -> String {
        format!("roots.{}.{}", self.root.value(), self.root_field.path())
    }

    pub fn category(&self) -> InputCategory {
        self.root_field.category()
    }

    pub fn path_relevance(&self) -> InputPathRelevance {
        match self.root_field {
            RootField::Path => InputPathRelevance::OriginalCwd,
            _ => InputPathRelevance::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootPolicy {
    pub root: RootName,
}

impl RootPolicy {
    pub fn id(&self) -> String {
        format!("auth.agentDirectCommit.roots.{}", self.root.value())
    }

    pub fn category(&self) -> InputCategory {
        InputCategory::List
    }
}

#[cfg(test)]
pub(crate) mod oracle {
    pub mod decoder;

    fn decode_hex(hex: &str) -> String {
        let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
        assert!(remainder.is_empty(), "odd length hex field");
        let bytes = pairs
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        String::from_utf8(bytes).unwrap()
    }

    fn optional_hex(hex: &str) -> Option<String> {
        (hex != "-").then(|| decode_hex(hex))
    }

    pub fn rows(kind: &str) -> Vec<(Option<String>, String)> {
        // Frozen output of CfgTypesOracle.java, Kotlin 2.4.20 on JDK 25.0.2.
        include_str!("../tests/fixtures/cfg-types-jvm.tsv")
            .split_terminator('\n')
            .filter_map(|line| {
                let mut columns = line.split('\t');
                (columns.next()? == kind).then(|| {
                    (
                        optional_hex(columns.next().unwrap()),
                        optional_hex(columns.next().unwrap()).unwrap(),
                    )
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{TomlTree, TomlValue};

    #[test]
    fn leftover_local_enabled_is_ignored_like_an_unknown_key() {
        let input = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/config-policy/unknown-local-keys.toml"
        ));
        let tree = TomlTree::parse(Path::new("plainbase.toml"), input.as_bytes()).unwrap();
        let TomlValue::Table(local) = tree.root().get("local").unwrap().value() else {
            panic!("expected a local table");
        };
        assert_eq!(local.iter().len(), 2);
        assert!(local.get("enabled").is_some());
        for (key, _) in local.iter() {
            assert!(
                !Setting::ENTRIES.iter().any(|setting| setting
                    .file_path()
                    .and_then(|path| path.strip_prefix("local."))
                    == Some(key)),
                "unexpected known setting local.{key}"
            );
        }
    }

    #[test]
    fn fixed_catalog_metadata_matches_the_jvm_dump_in_declaration_order() {
        let rows = oracle::rows("setting");
        assert_eq!(rows.len(), Setting::ENTRIES.len());
        for (setting, (label, expected)) in Setting::ENTRIES.iter().zip(rows) {
            let input = ConfigInput::Setting(*setting);
            let actual = format!(
                "{}|{}|{}|{}|{}|{}",
                setting.env_name().unwrap_or("-"),
                setting.file_path().unwrap_or("-"),
                input.id(),
                input.category().name(),
                input.sensitivity().name(),
                input.path_relevance().name()
            );
            assert_eq!(actual, expected, "{label:?}");
        }
    }

    #[test]
    fn environment_reads_only_the_declared_alias_without_trimming_or_fallback() {
        let env = IndexMap::from([
            ("HOME".to_owned(), " /home ü ".to_owned()),
            ("theme.light".to_owned(), "paper.css".to_owned()),
            ("DATA_DIR".to_owned(), String::new()),
        ]);
        assert_eq!(
            ConfigInputCatalog::environment(&env, Setting::Home),
            Some(" /home ü ")
        );
        assert_eq!(
            ConfigInputCatalog::environment(&env, Setting::DataDir),
            Some("")
        );
        assert_eq!(
            ConfigInputCatalog::environment(&env, Setting::ThemeLight),
            None
        );
        assert_eq!(
            ConfigInputCatalog::environment(&env, Setting::ContentDir),
            None
        );
    }

    #[test]
    fn dynamic_inputs_keep_root_identity_category_and_path_relevance() {
        let paths = [
            "backend",
            "path",
            "editable",
            "history",
            "displayName",
            "includes",
            "excludes",
            "folderLabels",
            "discussionsEnabled",
        ];
        let categories = [
            InputCategory::Text,
            InputCategory::Path,
            InputCategory::Boolean,
            InputCategory::Text,
            InputCategory::Text,
            InputCategory::List,
            InputCategory::List,
            InputCategory::Labels,
            InputCategory::Boolean,
        ];
        for ((field, path), category) in RootField::ENTRIES.into_iter().zip(paths).zip(categories) {
            let input = ConfigInput::RootLeaf(RootLeaf {
                root: RootName::PRIMARY,
                root_field: field,
            });
            assert_eq!(input.id(), format!("roots.docs.{path}"));
            assert_eq!(input.category(), category);
            assert_eq!(input.sensitivity(), InputSensitivity::Nonsecret);
            assert_eq!(
                input.path_relevance(),
                if field == RootField::Path {
                    InputPathRelevance::OriginalCwd
                } else {
                    InputPathRelevance::None
                }
            );
        }
        let policy = ConfigInput::RootPolicy(RootPolicy {
            root: RootName::require("notes").unwrap(),
        });
        assert_eq!(policy.id(), "auth.agentDirectCommit.roots.notes");
        assert_eq!(policy.category(), InputCategory::List);
        assert_eq!(policy.sensitivity(), InputSensitivity::Nonsecret);
        assert_eq!(policy.path_relevance(), InputPathRelevance::None);
    }
}
