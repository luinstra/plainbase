//! The closed catalog of configuration inputs: settings, root fields and their metadata.

use indexmap::IndexMap;
use plainbase_domain::root::RootName;

/// Closed vocabulary: unknown environment and configuration file keys are not dependencies.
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
    ($( $name:ident => ($source:ident $alias:literal $(env $env:literal)?, $category:ident, $sensitivity:ident) ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Setting { $( $name ),+ }

        impl Setting {
            pub const ENTRIES: &'static [Self] = &[$(Self::$name),+];

            pub fn id(self) -> &'static str {
                match self { $( Self::$name => $alias ),+ }
            }

            pub const fn env_name(self) -> Option<&'static str> {
                match self { $( Self::$name => settings!(@env $source $alias $(env $env)?) ),+ }
            }

            pub const fn file_path(self) -> Option<&'static str> {
                match self { $( Self::$name => settings!(@file $source $alias) ),+ }
            }

            pub const fn category(self) -> InputCategory {
                match self { $( Self::$name => InputCategory::$category ),+ }
            }

            pub const fn sensitivity(self) -> InputSensitivity {
                match self { $( Self::$name => InputSensitivity::$sensitivity ),+ }
            }
        }
    };
    (@env file $file:literal env $env:literal) => { Some($env) };
    (@env file $file:literal) => { None };
    (@env env $env:literal) => { Some($env) };
    (@file file $file:literal) => { Some($file) };
    (@file env $env:literal) => { None };
}

settings! {
    DataDir => (env "DATA_DIR", Path, Nonsecret),
    Home => (env "HOME", Path, Nonsecret),
    ContentDir => (file "contentDir" env "CONTENT_DIR", Path, Nonsecret),
    Host => (file "host" env "PLAINBASE_HOST", Text, Nonsecret),
    Port => (file "port" env "PLAINBASE_PORT", Integer, Nonsecret),
    MaxWriteBodyBytes => (file "maxWriteBodyBytes" env "PLAINBASE_MAX_WRITE_BODY_BYTES", Integer, Nonsecret),
    MaxAssetBytes => (file "maxAssetBytes" env "PLAINBASE_MAX_ASSET_BYTES", Integer, Nonsecret),
    GitEnabled => (file "git.enabled" env "PLAINBASE_GIT_ENABLED", Boolean, Nonsecret),
    GitAuthorName => (file "git.authorName" env "PLAINBASE_GIT_AUTHOR_NAME", Text, Nonsecret),
    GitAuthorEmail => (file "git.authorEmail" env "PLAINBASE_GIT_AUTHOR_EMAIL", Text, Nonsecret),
    AuthMode => (file "auth.mode" env "PLAINBASE_AUTH_MODE", Text, Nonsecret),
    TrustedProxy => (file "auth.trustedProxy" env "PLAINBASE_TRUSTED_PROXY", List, Nonsecret),
    InsecureHttp => (file "auth.insecureHttp" env "PLAINBASE_INSECURE_HTTP", Boolean, Nonsecret),
    ProxySecret => (file "auth.proxySecret" env "PLAINBASE_PROXY_SECRET", Secret, Secret),
    ProxyIdentityHeader => (file "auth.proxyIdentityHeader" env "PLAINBASE_PROXY_IDENTITY_HEADER", Text, Nonsecret),
    AgentDirectCommitGlobs => (file "auth.agentDirectCommit.globs" env "PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", List, Nonsecret),
    McpAllowedHosts => (file "auth.mcpAllowedHosts" env "PLAINBASE_MCP_ALLOWED_HOSTS", List, Nonsecret),
    McpAllowedOrigins => (file "auth.mcpAllowedOrigins" env "PLAINBASE_MCP_ALLOWED_ORIGINS", List, Nonsecret),
    StorageBackend => (file "storage.backend" env "PLAINBASE_STORAGE_BACKEND", Text, Nonsecret),
    S3Endpoint => (file "storage.object.endpoint" env "PLAINBASE_S3_ENDPOINT", Endpoint, Endpoint),
    S3Bucket => (file "storage.object.bucket" env "PLAINBASE_S3_BUCKET", Text, Nonsecret),
    S3Region => (file "storage.object.region" env "PLAINBASE_S3_REGION", Text, Nonsecret),
    S3Prefix => (file "storage.object.prefix" env "PLAINBASE_S3_PREFIX", Text, Nonsecret),
    S3PathStyle => (file "storage.object.pathStyle" env "PLAINBASE_S3_PATH_STYLE", Boolean, Nonsecret),
    S3PollSeconds => (file "storage.object.pollSeconds" env "PLAINBASE_S3_POLL_SECONDS", Integer, Nonsecret),
    S3AccessKeyId => (env "PLAINBASE_S3_ACCESS_KEY_ID", Secret, Secret),
    S3SecretAccessKey => (env "PLAINBASE_S3_SECRET_ACCESS_KEY", Secret, Secret),
    Theme => (file "theme", Theme, Nonsecret),
    ThemeLight => (file "theme.light", Theme, Nonsecret),
    ThemeDark => (file "theme.dark", Theme, Nonsecret),
    Public => (file "public" env "PLAINBASE_PUBLIC", Boolean, Nonsecret),
}

impl Setting {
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
        // Recorded from Plainbase 0.7.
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
    fn fixed_catalog_metadata_matches_the_oracle_dump_in_declaration_order() {
        let rows = oracle::rows("setting");
        let (jvm_settings, added_settings) = Setting::ENTRIES.split_at(rows.len());
        let metadata = |setting: Setting| {
            let input = ConfigInput::Setting(setting);
            format!(
                "{}|{}|{}|{}|{}|{}",
                setting.env_name().unwrap_or("-"),
                setting.file_path().unwrap_or("-"),
                input.id(),
                input.category().name(),
                input.sensitivity().name(),
                input.path_relevance().name()
            )
        };
        for (setting, (label, expected)) in jvm_settings.iter().zip(rows) {
            assert_eq!(metadata(*setting), expected, "{label:?}");
        }
        assert_eq!(added_settings, &[Setting::Public]);
        assert_eq!(
            metadata(Setting::Public),
            "PLAINBASE_PUBLIC|public|public|BOOLEAN|NONSECRET|NONE"
        );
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
