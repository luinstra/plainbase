//! The application configuration snapshot and its defaults.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{AuthConfig, ConfigSource, GitConfig, RootsConfig, StorageConfig, ThemeConfig};

/// Application configuration. Environment overrides defaults; ConfigLoader layers DATA_DIR/plainbase.toml.
/// Secrets stay in env. The credential-free spike uses env-only loading; the server and state-sharing CLIs
/// use file loading so their decisions match serve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainbaseConfig {
    // Keep declared paths without observing the filesystem. As in domain RootBackend,
    // PathBuf equality ignores interior '.' components, so unnormalized inputs differing only there compare equal.
    pub content_dir: PathBuf,
    pub data_dir: PathBuf,
    pub host: String,
    pub port: i32,
    /// PUT page body cap. Responses carry the configured max_bytes; the numeric default is not frozen.
    pub max_write_body_bytes: i64,
    /// Separate, larger binary-asset cap. Raising either preserves the configured max_bytes wire contract.
    pub max_asset_bytes: i64,
    /// History enablement tri-state and commit identity (ADR-0006).
    pub git: GitConfig,
    /// Bind-guard and secure-context inputs (ADR-0008).
    pub auth: AuthConfig,
    /// Requests whole-app public mode.
    pub public: bool,
    /// Local filesystem authority or an S3-compatible bucket.
    pub storage: StorageConfig,
    /// Warn when object mode ignores explicitly selected CONTENT_DIR.
    pub content_dir_source: ConfigSource,
    /// Parsed topology or legacy synthesis. Defaults run only at construction; clone/struct updates
    /// of content_dir or storage retain the prior topology.
    // Cloning retains the roots snapshot's identity (the same `Arc`).
    pub roots: Arc<RootsConfig>,
    pub theme: ThemeConfig,
}

impl PlainbaseConfig {
    pub const VERSION: &'static str = match option_env!("PLAINBASE_RELEASE_VERSION") {
        Some(version) => version,
        None => env!("CARGO_PKG_VERSION"),
    };
    pub const DEFAULT_PORT: i32 = 8080;
    /// CLI writes extras only, so an environment-selected primary stays unfrozen.
    pub const MANAGED_ROOTS_FILE: &'static str = "roots.toml";
    /// Pre-conversion roots file kept for rollback and recovery.
    pub const LEGACY_MANAGED_ROOTS_FILE: &'static str = "roots.conf";
    /// Plainbase 0.7's last-known-good copy of `roots.conf`, which a converted data directory may still hold.
    pub const LEGACY_MANAGED_ROOTS_BACKUP_FILE: &'static str = "roots.conf.bak";
    /// Loopback bind default (ADR-0008).
    pub const DEFAULT_HOST: &'static str = "127.0.0.1";
    /// 1 MiB, configurable; max_bytes in a 413 response is authoritative.
    pub const DEFAULT_MAX_WRITE_BODY_BYTES: i64 = 1_048_576;
    /// 10 MiB, configurable rather than a frozen numeric contract.
    pub const DEFAULT_MAX_ASSET_BYTES: i64 = 10_485_760;
    /// Default Git author/committer identity.
    pub const DEFAULT_GIT_AUTHOR_NAME: &'static str = "Plainbase";
    pub const DEFAULT_GIT_AUTHOR_EMAIL: &'static str = "plainbase@localhost";
    /// Default proxy identity header.
    pub const DEFAULT_PROXY_IDENTITY_HEADER: &'static str = "X-Forwarded-User";
    /// Default signing region.
    pub const DEFAULT_S3_REGION: &'static str = "auto";
    /// Default watch/reconcile interval in seconds.
    pub const DEFAULT_S3_POLL_SECONDS: i64 = 60;

    /// The four required values, with every other field defaulted.
    pub fn new(content_dir: PathBuf, data_dir: PathBuf, host: String, port: i32) -> Self {
        let storage = StorageConfig::default();
        let roots = Arc::new(RootsConfig::synthesized(&content_dir, &storage));
        Self {
            content_dir,
            data_dir,
            host,
            port,
            max_write_body_bytes: Self::DEFAULT_MAX_WRITE_BODY_BYTES,
            max_asset_bytes: Self::DEFAULT_MAX_ASSET_BYTES,
            git: GitConfig::default(),
            auth: AuthConfig::default(),
            public: false,
            storage,
            content_dir_source: ConfigSource::Default,
            roots,
            theme: ThemeConfig::default(),
        }
    }

    /// App-owned SQLite state.
    pub fn app_database_path(&self) -> PathBuf {
        self.data_dir.join("plainbase.db")
    }

    /// Machine-managed roots beside plainbase.toml.
    pub fn managed_roots_path(&self) -> PathBuf {
        self.data_dir.join(Self::MANAGED_ROOTS_FILE)
    }

    /// Rebuildable search state.
    pub fn search_database_path(&self) -> PathBuf {
        self.data_dir.join("search.db")
    }

    /// Rebuildable discussion state.
    pub fn discussion_database_path(&self) -> PathBuf {
        self.data_dir.join("discussions.db")
    }

    /// Local primary, or the legacy path needed by object-mode mirrors and CLI seams.
    pub fn main_content_root(&self) -> &Path {
        self.roots
            .primary()
            .local_path()
            .unwrap_or(&self.content_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RootsOrigin, StorageBackend};

    #[test]
    fn version_uses_release_stamp_or_cargo_package_version() {
        if let Some(release_version) = option_env!("PLAINBASE_RELEASE_VERSION") {
            assert_eq!(PlainbaseConfig::VERSION, release_version);
        } else {
            assert_eq!(PlainbaseConfig::VERSION, env!("CARGO_PKG_VERSION"));
        }
    }

    #[test]
    fn debug_redacts_storage_and_auth_secrets() {
        let mut config = PlainbaseConfig::new(
            "/content".into(),
            "/data".into(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.storage.access_key_id = Some("sentinel-access-key".to_owned());
        config.storage.secret_access_key = Some("sentinel-secret-key".to_owned());
        config.auth.proxy_secret = Some("sentinel-proxy-secret".to_owned());
        for debug in [format!("{config:?}"), format!("{config:#?}")] {
            assert!(!debug.contains("sentinel-"), "secret leaked through Debug");
            assert_eq!(debug.matches("[REDACTED]").count(), 3);
        }
    }

    #[test]
    fn default_roots_are_constructed_once_copy_content_dir_retains_them_without_validation() {
        let original_content = PathBuf::from("/missing/original-content");
        let replacement_content = PathBuf::from("/missing/replacement-content");
        let original = PlainbaseConfig::new(
            original_content.clone(),
            "/missing/data".into(),
            "127.0.0.1".to_owned(),
            8080,
        );
        assert_eq!(original.roots.origin, RootsOrigin::Synthesized);
        assert_eq!(
            original.roots.primary().local_path(),
            Some(original_content.as_path())
        );
        assert!(Arc::ptr_eq(&original.roots, &original.roots));
        let copied = PlainbaseConfig {
            content_dir: replacement_content.clone(),
            ..original.clone()
        };
        assert_eq!(copied.content_dir, replacement_content);
        assert!(Arc::ptr_eq(&copied.roots, &original.roots));
        assert_eq!(
            copied.roots.primary().local_path(),
            Some(original_content.as_path())
        );
        let explicit_roots = Arc::new(RootsConfig::synthesized(
            &replacement_content,
            &copied.storage,
        ));
        let replaced = PlainbaseConfig {
            roots: explicit_roots,
            ..copied
        };
        assert_eq!(
            replaced.roots.primary().local_path(),
            Some(replacement_content.as_path())
        );
    }

    #[test]
    fn constructor_sets_defaults_paths_and_object_fallback() {
        let mut config = PlainbaseConfig::new(
            "/content".into(),
            "/state/../data".into(),
            "127.0.0.1".to_owned(),
            8080,
        );
        assert_eq!(config.max_write_body_bytes, 1_048_576);
        assert_eq!(config.max_asset_bytes, 10_485_760);
        assert_eq!(
            config.git,
            GitConfig {
                enabled: None,
                author_name: "Plainbase".to_owned(),
                author_email: "plainbase@localhost".to_owned()
            }
        );
        assert_eq!(config.auth, AuthConfig::default());
        assert_eq!(config.storage, StorageConfig::default());
        assert_eq!(config.content_dir_source, ConfigSource::Default);
        assert_eq!(
            config.theme,
            ThemeConfig {
                selection: plainbase_domain::theming::ThemeSelection::BUNDLED,
                named: vec![],
                roots: vec![],
                rejections: vec![]
            }
        );
        assert_eq!(
            config.app_database_path().as_os_str(),
            "/state/../data/plainbase.db"
        );
        assert_eq!(
            config.managed_roots_path().as_os_str(),
            "/state/../data/roots.toml"
        );
        assert_eq!(
            config.search_database_path().as_os_str(),
            "/state/../data/search.db"
        );
        assert_eq!(
            config.discussion_database_path().as_os_str(),
            "/state/../data/discussions.db"
        );
        assert_eq!(config.main_content_root(), Path::new("/content"));
        config.storage.backend = StorageBackend::Object;
        assert_eq!(config.main_content_root(), Path::new("/content"));
        config.roots = Arc::new(RootsConfig::synthesized(
            &config.content_dir,
            &config.storage,
        ));
        assert_eq!(config.main_content_root(), config.content_dir);
        config.content_dir = "/replacement".into();
        assert_eq!(config.main_content_root(), Path::new("/replacement"));
    }
}
