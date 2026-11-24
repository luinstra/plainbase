//! Port of `server/src/test/kotlin/com/plainbase/frameworks/config/PlainbaseConfigTest.kt`.

use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;
use plainbase_config::{
    AuthMode, ConfigBootInspector, ConfigLoadError, ConfigLoader, ConfigSource, ConfigValuePolicy,
    DecoderInputError, PlainbaseConfig, RootsConfig, StorageBackend, StorageConfig, TomlParseError,
    TransportSecurityPolicy,
};
use plainbase_domain::content::TreePath;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

const OPERATOR_FILE: &str = "plainbase.toml";

/// An explicit state directory that env-only loading never opens.
fn config_test_env(overrides: &[(&str, &str)]) -> IndexMap<String, String> {
    with(
        &IndexMap::from([(
            "DATA_DIR".to_owned(),
            "/plainbase-config-test-unused".to_owned(),
        )]),
        overrides,
    )
}

/// A copy of `env` with each override added, replacing the value of a name already present.
fn with(env: &IndexMap<String, String>, overrides: &[(&str, &str)]) -> IndexMap<String, String> {
    let mut env = env.clone();
    env.extend(
        overrides
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    env
}

/// A copy of `env` without `name`, keeping the order of the remaining names.
fn without(env: &IndexMap<String, String>, name: &str) -> IndexMap<String, String> {
    let mut env = env.clone();
    env.shift_remove(name);
    env
}

/// The complete object-storage environment, with credentials.
fn object_env(overrides: &[(&str, &str)]) -> IndexMap<String, String> {
    with(
        &config_test_env(&[
            ("PLAINBASE_STORAGE_BACKEND", "object"),
            (
                "PLAINBASE_S3_ENDPOINT",
                "https://acct.r2.cloudflarestorage.com",
            ),
            ("PLAINBASE_S3_BUCKET", "docs"),
            ("PLAINBASE_S3_ACCESS_KEY_ID", "AKIA"),
            ("PLAINBASE_S3_SECRET_ACCESS_KEY", "shh"),
        ]),
        overrides,
    )
}

fn text(path: &Path) -> Result<String, Box<dyn Error>> {
    Ok(path.to_str().ok_or("temporary paths are UTF-8")?.to_owned())
}

/// The JVM loader resolves relative inputs and the legacy probe against the process directory by default.
fn cwd() -> PathBuf {
    std::env::current_dir().expect("the test process has a working directory")
}

fn from_env(env: &IndexMap<String, String>) -> Result<PlainbaseConfig, DecoderInputError> {
    ConfigLoader::from_env(env, &cwd())
}

fn from_env_and_file(env: &IndexMap<String, String>) -> Result<PlainbaseConfig, ConfigLoadError> {
    let cwd = cwd();
    ConfigLoader::from_env_and_file(env, &cwd, &cwd)
}

/// A fresh state directory, holding `plainbase.toml` when a document is given.
struct DataDir {
    _temp: TempDir,
    env: IndexMap<String, String>,
}

fn with_data_dir(conf: Option<&str>) -> Result<DataDir, Box<dyn Error>> {
    let temp = tempfile::tempdir()?;
    if let Some(conf) = conf {
        fs::write(temp.path().join(OPERATOR_FILE), conf)?;
    }
    let env = IndexMap::from([("DATA_DIR".to_owned(), text(temp.path())?)]);
    Ok(DataDir { _temp: temp, env })
}

fn decode_error(error: ConfigLoadError) -> Result<DecoderInputError, Box<dyn Error>> {
    match error {
        ConfigLoadError::Decode(error) => Ok(error),
        other => Err(format!("expected a decoder refusal, got {other:?}").into()),
    }
}

#[test]
fn from_env_and_file_reads_a_value_from_plainbase_conf() -> TestResult {
    let data = with_data_dir(Some("[auth]\nmode = \"builtin\"\n"))?;
    assert_eq!(from_env_and_file(&data.env)?.auth.mode, AuthMode::Builtin);
    Ok(())
}

#[test]
fn env_overrides_the_file_for_a_string_key_auth_mode() -> TestResult {
    let data = with_data_dir(Some("[auth]\nmode = \"builtin\"\n"))?;
    let config = from_env_and_file(&with(&data.env, &[("PLAINBASE_AUTH_MODE", "proxy")]))?;
    assert_eq!(config.auth.mode, AuthMode::Proxy);
    Ok(())
}

#[test]
fn env_overrides_the_file_for_a_list_key_auth_trusted_proxy() -> TestResult {
    let data = with_data_dir(Some("[auth]\ntrustedProxy = [\"10.0.0.0/8\"]\n"))?;
    let file_only = from_env_and_file(&data.env)?;
    assert_eq!(file_only.auth.trusted_proxy_cidrs, ["10.0.0.0/8"]);

    let overridden = from_env_and_file(&with(
        &data.env,
        &[("PLAINBASE_TRUSTED_PROXY", "192.168.0.0/16, 172.16.0.0/12")],
    ))?;
    assert_eq!(
        overridden.auth.trusted_proxy_cidrs,
        ["192.168.0.0/16", "172.16.0.0/12"]
    );
    Ok(())
}

#[test]
fn a_key_absent_from_both_env_and_file_falls_to_the_default() -> TestResult {
    let data = with_data_dir(None)?;
    let config = from_env_and_file(&data.env)?;
    assert_eq!(config.auth.mode, AuthMode::Off);
    assert!(config.auth.trusted_proxy_cidrs.is_empty());
    assert!(!config.auth.insecure_http);
    assert!(config.auth.agent_direct_commit_globs.is_empty());
    // Proxy fields default to no secret and the X-Forwarded-User identity header.
    assert_eq!(config.auth.proxy_secret, None);
    assert_eq!(config.auth.proxy_identity_header, "X-Forwarded-User");
    Ok(())
}

// The proxy secret and identity header are read env first, then the file, then the default.
#[test]
fn plainbase_proxy_secret_reads_from_env_the_identity_header_defaults_to_x_forwarded_user()
-> TestResult {
    assert_eq!(
        from_env(&config_test_env(&[("PLAINBASE_PROXY_SECRET", "s3cr3t")]))?
            .auth
            .proxy_secret
            .as_deref(),
        Some("s3cr3t")
    );
    assert_eq!(
        from_env(&config_test_env(&[]))?.auth.proxy_identity_header,
        "X-Forwarded-User"
    );
    Ok(())
}

#[test]
fn plainbase_proxy_identity_header_env_wins_over_file_over_the_default_a_blank_config_falls_back()
-> TestResult {
    let data = with_data_dir(Some(
        "[auth]\nproxyIdentityHeader = \"X-Auth-Request-User\"\n",
    ))?;
    assert_eq!(
        from_env_and_file(&data.env)?.auth.proxy_identity_header,
        "X-Auth-Request-User"
    );
    assert_eq!(
        from_env_and_file(&with(
            &data.env,
            &[("PLAINBASE_PROXY_IDENTITY_HEADER", "X-SSO-Subject")]
        ))?
        .auth
        .proxy_identity_header,
        "X-SSO-Subject"
    );
    // A blank env value falls back to the default, never an empty header name.
    assert_eq!(
        from_env_and_file(&with(
            &data.env,
            &[("PLAINBASE_PROXY_IDENTITY_HEADER", "   ")]
        ))?
        .auth
        .proxy_identity_header,
        "X-Forwarded-User"
    );
    Ok(())
}

#[test]
fn proxy_secret_falls_back_to_the_file_and_env_overrides_it() -> TestResult {
    let data = with_data_dir(Some("[auth]\nproxySecret = \"file-secret\"\n"))?;
    assert_eq!(
        from_env_and_file(&data.env)?.auth.proxy_secret.as_deref(),
        Some("file-secret")
    );
    assert_eq!(
        from_env_and_file(&with(
            &data.env,
            &[("PLAINBASE_PROXY_SECRET", "env-secret")]
        ))?
        .auth
        .proxy_secret
        .as_deref(),
        Some("env-secret")
    );
    Ok(())
}

#[test]
fn a_missing_plainbase_conf_is_a_clean_no_op_from_env_and_file_equals_from_env_field_for_field()
-> TestResult {
    let data = with_data_dir(None)?;
    assert_eq!(from_env_and_file(&data.env)?, from_env(&data.env)?);
    Ok(())
}

#[test]
fn a_malformed_auth_mode_fails_fast_naming_the_legal_values() -> TestResult {
    let data = with_data_dir(Some("[auth]\nmode = \"nonsense\"\n"))?;
    let failure = decode_error(
        from_env_and_file(&data.env)
            .err()
            .ok_or("an unknown auth.mode must refuse")?,
    )?;
    assert!(
        matches!(failure, DecoderInputError::AuthMode(_)),
        "{failure:?}"
    );
    let message = failure.to_string();
    for part in ["auth.mode", "off", "builtin", "proxy"] {
        assert!(message.contains(part), "{message}");
    }
    Ok(())
}

#[test]
fn loader_preserves_content_dir_insecure_storage_roots_history_port_then_auth_failure_order()
-> TestResult {
    let base = tempfile::tempdir()?;
    let data = base.path().join("data");
    fs::create_dir(&data)?;
    let content = text(&base.path().join("content"))?;
    let env = IndexMap::from([
        ("DATA_DIR".to_owned(), text(&data)?),
        ("CONTENT_DIR".to_owned(), content.clone()),
    ]);
    let file = data.join(OPERATOR_FILE);
    let refusal = |overrides: &[(&str, &str)]| -> Result<DecoderInputError, Box<dyn Error>> {
        decode_error(
            from_env_and_file(&with(&env, overrides))
                .err()
                .ok_or("the configuration must refuse")?,
        )
    };

    fs::write(&file, "contentDir = []")?;
    let content_failure = refusal(&[("PLAINBASE_INSECURE_HTTP", "yes")])?;
    assert!(
        matches!(content_failure, DecoderInputError::WrongType { .. }),
        "{content_failure:?}"
    );
    assert_eq!(
        content_failure
            .to_string()
            .replace(&text(&data)?, "<DATA_DIR>"),
        "<DATA_DIR>/plainbase.toml: 1: contentDir has type LIST rather than STRING"
    );

    let notes = text(&base.path().join("notes"))?;
    fs::write(
        &file,
        format!(
            "contentDir = \"{content}\"\nstorage.backend = \"object\"\n[roots.notes]\npath = \"{notes}\"\n"
        ),
    )?;
    assert_eq!(
        refusal(&[("PLAINBASE_INSECURE_HTTP", "yes")])?.to_string(),
        "PLAINBASE_INSECURE_HTTP must be one of 1/0/true/false, got 'yes'"
    );
    assert_eq!(
        refusal(&[("PLAINBASE_INSECURE_HTTP", "0")])?.to_string(),
        "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)"
    );
    assert_eq!(
        refusal(&[
            ("PLAINBASE_STORAGE_BACKEND", "local"),
            ("PLAINBASE_PORT", "bad")
        ])?
        .to_string(),
        "[roots] must declare a root named 'docs' (the required, reserved primary): [roots.docs] with path = ..."
    );

    let docs = text(&base.path().join("docs"))?;
    fs::write(
        &file,
        format!("[roots.docs]\npath = \"{docs}\"\nhistory = \"native\"\n"),
    )?;
    assert_eq!(
        refusal(&[
            ("PLAINBASE_GIT_ENABLED", "false"),
            ("PLAINBASE_PORT", "bad"),
            ("PLAINBASE_AUTH_MODE", "not-a-mode"),
        ])?
        .to_string(),
        "roots.docs.history = native and git.enabled = false contradict each other: one claims primary's git \
         repository, the other turns git off. Set exactly one of them."
    );

    fs::write(
        &file,
        format!("[roots.docs]\npath = \"{docs}\"\nhistory = \"off\"\n"),
    )?;
    assert_eq!(
        refusal(&[
            ("PLAINBASE_PORT", "bad"),
            ("PLAINBASE_AUTH_MODE", "not-a-mode")
        ])?
        .to_string(),
        "PLAINBASE_PORT must be an integer, got 'bad'"
    );
    assert_eq!(
        refusal(&[
            ("PLAINBASE_PORT", "8080"),
            ("PLAINBASE_AUTH_MODE", "not-a-mode")
        ])?
        .to_string(),
        "Unknown auth.mode 'not-a-mode' - legal values: off, builtin, proxy"
    );
    Ok(())
}

#[test]
fn auth_mode_precedes_cidrs_which_precede_main_direct_commit_globs() -> TestResult {
    let env = config_test_env(&[]);
    let refusal = |overrides: &[(&str, &str)]| -> Result<String, Box<dyn Error>> {
        Ok(from_env(&with(&env, overrides))
            .err()
            .ok_or("the environment must refuse")?
            .to_string())
    };
    assert_eq!(
        refusal(&[
            ("PLAINBASE_AUTH_MODE", "not-a-mode"),
            ("PLAINBASE_TRUSTED_PROXY", "not-a-cidr"),
            ("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", "bad/../glob"),
        ])?,
        "Unknown auth.mode 'not-a-mode' - legal values: off, builtin, proxy"
    );
    assert_eq!(
        refusal(&[
            ("PLAINBASE_TRUSTED_PROXY", "not-a-cidr"),
            ("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", "bad/../glob"),
        ])?,
        "PLAINBASE_TRUSTED_PROXY contains an unparseable CIDR: 'not-a-cidr' (expected a.b.c.d/n or IPv6/n)"
    );
    assert_eq!(
        refusal(&[
            ("PLAINBASE_TRUSTED_PROXY", "10.0.0.0/8"),
            ("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", "bad/../glob"),
        ])?,
        "agentDirectCommit glob must not contain a '.' or '..' segment: 'bad/../glob'"
    );
    Ok(())
}

#[test]
fn an_env_main_glob_override_still_eagerly_reads_a_wrong_typed_file_glob_spelling() -> TestResult {
    let base = tempfile::tempdir()?;
    let data = base.path().join("data");
    fs::create_dir(&data)?;
    let env = IndexMap::from([
        ("DATA_DIR".to_owned(), text(&data)?),
        (
            "PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS".to_owned(),
            "docs/**".to_owned(),
        ),
    ]);
    for spelling in [
        "auth.agentDirectCommit.globs",
        "auth.agentDirectCommit.roots.docs",
    ] {
        fs::write(data.join(OPERATOR_FILE), format!("{spelling} = 17"))?;
        let failure = decode_error(
            from_env_and_file(&env)
                .err()
                .ok_or("a wrong-typed file glob must refuse")?,
        )?;
        assert!(
            matches!(failure, DecoderInputError::WrongType { .. }),
            "{failure:?}"
        );
        assert_eq!(
            failure.to_string().replace(&text(&data)?, "<DATA_DIR>"),
            format!("<DATA_DIR>/plainbase.toml: 1: {spelling} has type INTEGER rather than LIST")
        );
    }
    Ok(())
}

// A present env key is authoritative: a malformed value fails fast and never silently falls
// through to the file or the default, which would be the opposite of the env always winning.

#[test]
fn the_default_bind_host_is_loopback_out_of_the_box_serve_never_silently_exposes() -> TestResult {
    assert_eq!(
        from_env(&config_test_env(&[]))?.host,
        PlainbaseConfig::DEFAULT_HOST
    );
    assert_eq!(PlainbaseConfig::DEFAULT_HOST, "127.0.0.1");
    Ok(())
}

#[test]
fn a_present_but_malformed_plainbase_port_fails_fast_never_falls_through_to_the_file_default()
-> TestResult {
    let data = with_data_dir(Some("port = 9000"))?;
    let failure = decode_error(
        from_env_and_file(&with(&data.env, &[("PLAINBASE_PORT", "80x0")]))
            .err()
            .ok_or("a malformed port must refuse")?,
    )?;
    assert!(failure.to_string().contains("PLAINBASE_PORT"), "{failure}");
    Ok(())
}

#[test]
fn a_present_but_malformed_plainbase_max_write_body_bytes_fails_fast() -> TestResult {
    let failure = from_env(&config_test_env(&[(
        "PLAINBASE_MAX_WRITE_BODY_BYTES",
        "lots",
    )]))
    .err()
    .ok_or("a malformed size must refuse")?;
    assert!(
        failure
            .to_string()
            .contains("PLAINBASE_MAX_WRITE_BODY_BYTES"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn a_present_but_non_positive_plainbase_max_asset_bytes_fails_fast() -> TestResult {
    let failure = from_env(&config_test_env(&[("PLAINBASE_MAX_ASSET_BYTES", "0")]))
        .err()
        .ok_or("a non-positive size must refuse")?;
    assert!(
        failure.to_string().contains("PLAINBASE_MAX_ASSET_BYTES"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn a_present_but_malformed_plainbase_insecure_http_fails_fast_no_silent_coercion_to_false()
-> TestResult {
    let failure = from_env(&config_test_env(&[("PLAINBASE_INSECURE_HTTP", "yes")]))
        .err()
        .ok_or("a malformed boolean must refuse")?;
    assert!(
        failure.to_string().contains("PLAINBASE_INSECURE_HTTP"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn plainbase_insecure_http_1_activates_the_override_the_value_the_bind_guard_message_documents_works()
-> TestResult {
    for (raw, expected) in [("1", true), ("true", true), ("0", false)] {
        assert_eq!(
            from_env(&config_test_env(&[("PLAINBASE_INSECURE_HTTP", raw)]))?
                .auth
                .insecure_http,
            expected,
            "{raw}"
        );
    }
    Ok(())
}

// Direct-commit globs are validated at load, as trusted proxy CIDRs are: a malformed pattern fails
// fast naming it, and a valid set survives unchanged and parses to commit globs through the accessor.

#[test]
fn a_malformed_plainbase_agent_direct_commit_globs_entry_fails_fast_at_load_naming_the_bad_pattern()
-> TestResult {
    let failure = from_env(&config_test_env(&[(
        "PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS",
        "docs/**, secrets/../etc",
    )]))
    .err()
    .ok_or("a malformed glob must refuse")?;
    assert!(failure.to_string().contains("secrets/../etc"), "{failure}");
    Ok(())
}

#[test]
fn valid_agent_direct_commit_globs_survive_load_and_parse_to_commit_globs_via_the_accessor()
-> TestResult {
    let config = from_env(&config_test_env(&[(
        "PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS",
        "docs/**, guides/*.md",
    )]))?;
    assert_eq!(
        config.auth.agent_direct_commit_globs,
        ["docs/**", "guides/*.md"]
    );
    let globs = ConfigValuePolicy::agent_direct_commit_globs(&config)?;
    assert_eq!(globs.len(), 2);
    assert!(globs[0].matches(&TreePath::require("docs/a/b.md")?));
    Ok(())
}

// A malformed trusted proxy CIDR fails fast at load. Dropping it silently would shrink or empty
// the allowlist and flip the fail-closed bind guard.

#[test]
fn a_mix_of_valid_invalid_cidrs_fails_fast_not_filtered_naming_the_offending_value() -> TestResult {
    let failure = from_env(&config_test_env(&[(
        "PLAINBASE_TRUSTED_PROXY",
        "10.0.0.0/8, not-a-cidr",
    )]))
    .err()
    .ok_or("an invalid CIDR must refuse")?;
    let message = failure.to_string();
    assert!(message.contains("PLAINBASE_TRUSTED_PROXY"), "{message}");
    assert!(message.contains("not-a-cidr"), "{message}");
    Ok(())
}

#[test]
fn a_no_prefix_address_no_n_fails_fast_a_bare_address_is_not_a_cidr() -> TestResult {
    let failure = from_env(&config_test_env(&[("PLAINBASE_TRUSTED_PROXY", "10.0.0.0")]))
        .err()
        .ok_or("a bare address must refuse")?;
    assert!(failure.to_string().contains("10.0.0.0"), "{failure}");
    Ok(())
}

#[test]
fn an_out_of_range_prefix_33_fails_fast() -> TestResult {
    let failure = from_env(&config_test_env(&[(
        "PLAINBASE_TRUSTED_PROXY",
        "10.0.0.0/33",
    )]))
    .err()
    .ok_or("an out-of-range prefix must refuse")?;
    assert!(failure.to_string().contains("10.0.0.0/33"), "{failure}");
    Ok(())
}

#[test]
fn a_single_valid_cidr_parses_an_empty_absent_plainbase_trusted_proxy_loads_with_empty_list()
-> TestResult {
    assert_eq!(
        from_env(&config_test_env(&[(
            "PLAINBASE_TRUSTED_PROXY",
            "192.168.0.0/16"
        )]))?
        .auth
        .trusted_proxy_cidrs,
        ["192.168.0.0/16"]
    );
    assert!(
        from_env(&config_test_env(&[]))?
            .auth
            .trusted_proxy_cidrs
            .is_empty()
    );
    Ok(())
}

#[test]
fn a_malformed_cidr_in_the_file_also_fails_fast_at_load() -> TestResult {
    let data = with_data_dir(Some("[auth]\ntrustedProxy = [\"bad-cidr\"]\n"))?;
    let failure = decode_error(
        from_env_and_file(&data.env)
            .err()
            .ok_or("an invalid file CIDR must refuse")?,
    )?;
    assert!(failure.to_string().contains("bad-cidr"), "{failure}");
    Ok(())
}

// A file boolean of the wrong type refuses, as a malformed environment boolean does; it is never swallowed.

#[test]
fn a_typod_bool_in_plainbase_conf_fails_fast_parity_with_the_env_bool_strict() -> TestResult {
    let data = with_data_dir(Some("[auth]\ninsecureHttp = \"yes\"\n"))?;
    let failure = decode_error(
        from_env_and_file(&data.env)
            .err()
            .ok_or("a string boolean must refuse")?,
    )?;
    assert!(
        matches!(failure, DecoderInputError::WrongType { .. }),
        "{failure:?}"
    );
    let message = failure.to_string();
    assert!(message.contains("auth.insecureHttp"), "{message}");
    assert_eq!(
        message.replace(&data.env["DATA_DIR"], "<DATA_DIR>"),
        "<DATA_DIR>/plainbase.toml: 2: auth.insecureHttp has type STRING rather than BOOLEAN"
    );
    Ok(())
}

// Storage: a strict backend parse, and the required object-mode keys with their exact messages.

#[test]
fn storage_backend_defaults_to_local_with_the_q9_defaults_region_auto_no_prefix_path_style_60s_poll()
-> TestResult {
    let storage = from_env(&config_test_env(&[]))?.storage;
    assert_eq!(storage.backend, StorageBackend::Local);
    assert_eq!(storage.region, "auto");
    assert_eq!(storage.prefix, "");
    assert!(storage.path_style);
    assert_eq!(storage.poll_seconds, 60);
    Ok(())
}

#[test]
fn an_unknown_storage_backend_fails_fast_naming_the_legal_values_verbatim() -> TestResult {
    let failure = from_env(&config_test_env(&[("PLAINBASE_STORAGE_BACKEND", "nfs")]))
        .err()
        .ok_or("an unknown backend must refuse")?;
    assert_eq!(
        failure.to_string(),
        "Unknown storage.backend 'nfs' - legal values: local, object"
    );
    Ok(())
}

#[test]
fn object_mode_with_the_full_required_set_loads_credentials_come_from_env() -> TestResult {
    let storage = from_env(&object_env(&[]))?.storage;
    assert_eq!(storage.backend, StorageBackend::Object);
    assert_eq!(
        storage.endpoint.as_deref(),
        Some("https://acct.r2.cloudflarestorage.com")
    );
    assert_eq!(storage.bucket.as_deref(), Some("docs"));
    assert_eq!(storage.access_key_id.as_deref(), Some("AKIA"));
    assert_eq!(storage.secret_access_key.as_deref(), Some("shh"));
    Ok(())
}

const OBJECT_STORAGE_TOML: &str = "[storage]\nbackend = \"object\"\n\n[storage.object]\n\
     endpoint = \"https://acct.r2.cloudflarestorage.com\"\nbucket = \"docs\"\n";

#[test]
fn storage_backend_object_set_only_in_plainbase_conf_resolves_through_from_env_and_file_the_loader_the_data_dir_sharing_clis_adopt_reindex_now_share_with_serve_the_env_only_fast_path_would_read_it_as_local_b1()
-> TestResult {
    let data = with_data_dir(Some(OBJECT_STORAGE_TOML))?;
    // Credentials stay env-only and never live in the file; backend, endpoint and bucket come from the file.
    let creds = with(
        &data.env,
        &[
            ("PLAINBASE_S3_ACCESS_KEY_ID", "k"),
            ("PLAINBASE_S3_SECRET_ACCESS_KEY", "s"),
        ],
    );
    let from_file = from_env_and_file(&creds)?;
    assert_eq!(from_file.storage.backend, StorageBackend::Object);
    assert_eq!(
        from_file.storage.endpoint.as_deref(),
        Some("https://acct.r2.cloudflarestorage.com")
    );
    assert_eq!(from_file.storage.bucket.as_deref(), Some("docs"));
    // Env-only loading ignores the file and reads LOCAL, the wrong content authority for commands
    // that share DATA_DIR with serve; that is why they load the file too.
    assert_eq!(from_env(&creds)?.storage.backend, StorageBackend::Local);
    Ok(())
}

#[test]
fn object_mode_without_an_endpoint_fails_with_the_tabled_message_verbatim() -> TestResult {
    let failure = from_env(&without(&object_env(&[]), "PLAINBASE_S3_ENDPOINT"))
        .err()
        .ok_or("a missing endpoint must refuse")?;
    assert_eq!(
        failure.to_string(),
        "storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)"
    );
    Ok(())
}

#[test]
fn a_non_absolute_non_http_endpoint_fails_with_the_tabled_message_verbatim() -> TestResult {
    for endpoint in ["acct.r2.cloudflarestorage.com", "ftp://acct.example.com"] {
        let failure = from_env(&object_env(&[("PLAINBASE_S3_ENDPOINT", endpoint)]))
            .err()
            .ok_or("a non-http endpoint must refuse")?;
        assert_eq!(
            failure.to_string(),
            format!("storage.object.endpoint is not an absolute http(s) URL: '{endpoint}'")
        );
    }
    Ok(())
}

#[test]
fn object_mode_without_a_bucket_fails_with_the_tabled_message_verbatim() -> TestResult {
    let failure = from_env(&without(&object_env(&[]), "PLAINBASE_S3_BUCKET"))
        .err()
        .ok_or("a missing bucket must refuse")?;
    assert_eq!(
        failure.to_string(),
        "storage.object.bucket is required when storage.backend=object"
    );
    Ok(())
}

#[test]
fn object_mode_without_env_credentials_fails_with_the_combined_env_only_message_verbatim_either_half()
-> TestResult {
    let expected = "PLAINBASE_S3_ACCESS_KEY_ID and PLAINBASE_S3_SECRET_ACCESS_KEY are required when \
                    storage.backend=object (secrets stay in env, never plainbase.toml)";
    for missing in [
        "PLAINBASE_S3_SECRET_ACCESS_KEY",
        "PLAINBASE_S3_ACCESS_KEY_ID",
    ] {
        let failure = from_env(&without(&object_env(&[]), missing))
            .err()
            .ok_or("a missing credential must refuse")?;
        assert_eq!(failure.to_string(), expected, "{missing}");
    }
    Ok(())
}

#[test]
fn credentials_are_env_only_endpoint_bucket_from_plainbase_conf_still_demand_the_env_credentials()
-> TestResult {
    let data = with_data_dir(Some(OBJECT_STORAGE_TOML))?;
    let failure = decode_error(
        from_env_and_file(&data.env)
            .err()
            .ok_or("file storage without env credentials must refuse")?,
    )?;
    assert!(
        failure.to_string().contains("PLAINBASE_S3_ACCESS_KEY_ID"),
        "{failure}"
    );
    // With the env credentials supplied, the same file-backed config loads.
    let loaded = from_env_and_file(&with(
        &data.env,
        &[
            ("PLAINBASE_S3_ACCESS_KEY_ID", "k"),
            ("PLAINBASE_S3_SECRET_ACCESS_KEY", "s"),
        ],
    ))?;
    assert_eq!(loaded.storage.bucket.as_deref(), Some("docs"));
    Ok(())
}

#[test]
fn load_for_command_funnels_a_bad_object_mode_config_iae_into_a_clean_cmd_message_null_never_a_stack_trace_r2_2()
-> TestResult {
    let mut errors = Vec::new();
    let result = ConfigLoader::load_for_command(
        "serve",
        |line| errors.push(line),
        // Object storage without an endpoint is a decoder refusal; the funnel must catch it.
        || {
            Ok(from_env(&config_test_env(&[(
                "PLAINBASE_STORAGE_BACKEND",
                "object",
            )]))?)
        },
    )?;
    assert_eq!(result, None);
    assert_eq!(
        errors,
        [
            "serve: storage.object.endpoint is required when storage.backend=object (the R2/S3 endpoint URL)"
        ]
    );
    Ok(())
}

#[test]
fn load_for_command_also_funnels_a_malformed_plainbase_conf_hocon_config_exception_not_just_iae_r2_2()
-> TestResult {
    // An unclosed block is a syntax error from the parser.
    let data = with_data_dir(Some("storage { backend = "))?;
    let failure = from_env_and_file(&data.env)
        .err()
        .ok_or("a malformed operator file must refuse")?;
    assert!(
        matches!(
            failure,
            ConfigLoadError::Toml(TomlParseError::Syntax { .. })
        ),
        "{failure:?}"
    );
    let mut errors = Vec::new();
    let result = ConfigLoader::load_for_command(
        "admin",
        |line| errors.push(line),
        || from_env_and_file(&data.env),
    )?;
    assert_eq!(result, None);
    assert_eq!(errors, [format!("admin: {failure}")]);
    Ok(())
}

#[test]
fn load_for_command_lets_unrelated_io_failures_escape_and_preserves_successful_resolver_identity()
-> TestResult {
    // A failure to start the parser is the loader's only IO failure that is not a configuration
    // refusal, so it must reach the caller rather than the command's error output.
    let mut errors = Vec::new();
    let escaped = ConfigLoader::load_for_command(
        "serve",
        |line| errors.push(line),
        || {
            Err(ConfigLoadError::Toml(TomlParseError::Spawn {
                path: PathBuf::from(OPERATOR_FILE),
                source: io::Error::other("injected loader IO failure"),
            }))
        },
    );
    match escaped {
        Err(ConfigLoadError::Toml(TomlParseError::Spawn { path, source })) => {
            assert_eq!(path, Path::new(OPERATOR_FILE));
            assert_eq!(source.kind(), io::ErrorKind::Other);
            assert_eq!(source.to_string(), "injected loader IO failure");
        }
        other => return Err(format!("expected the injected failure, got {other:?}").into()),
    }
    assert!(errors.is_empty(), "{errors:?}");

    let expected = from_env(&config_test_env(&[]))?;
    let snapshot = expected.clone();
    let roots = Arc::clone(&expected.roots);
    let mut calls = 0;
    let resolved = ConfigLoader::load_for_command(
        "serve",
        |line| errors.push(line),
        || {
            calls += 1;
            Ok(expected)
        },
    )?
    .ok_or("a valid configuration must load")?;
    // The resolver's own value comes back: same contents and the same roots allocation.
    assert_eq!(resolved, snapshot);
    assert!(Arc::ptr_eq(&resolved.roots, &roots));
    assert_eq!(calls, 1);
    Ok(())
}

#[test]
fn a_malformed_storage_object_prefix_fails_the_tree_path_funnel_naming_the_key() -> TestResult {
    let failure = from_env(&object_env(&[("PLAINBASE_S3_PREFIX", "docs/../etc")]))
        .err()
        .ok_or("a malformed prefix must refuse")?;
    assert!(
        failure.to_string().contains("storage.object.prefix"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn prefix_path_style_poll_seconds_parse_strictly_in_object_mode() -> TestResult {
    let storage = from_env(&object_env(&[
        ("PLAINBASE_S3_PREFIX", "team/docs"),
        ("PLAINBASE_S3_PATH_STYLE", "0"),
        ("PLAINBASE_S3_POLL_SECONDS", "30"),
    ]))?
    .storage;
    assert_eq!(storage.prefix, "team/docs");
    assert!(!storage.path_style);
    assert_eq!(storage.poll_seconds, 30);
    for (name, raw) in [
        ("PLAINBASE_S3_POLL_SECONDS", "0"),
        ("PLAINBASE_S3_PATH_STYLE", "yes"),
    ] {
        let failure = from_env(&object_env(&[(name, raw)]))
            .err()
            .ok_or("a malformed object setting must refuse")?;
        assert!(failure.to_string().contains(name), "{failure}");
    }
    Ok(())
}

// Local mode never parses object settings: it names each configured one in a single startup
// warning, by the name it was set under, and never refuses for them.

#[test]
fn local_mode_ignores_storage_object_keys_naming_them_in_the_one_startup_warning_never_fatal()
-> TestResult {
    // The path style value is malformed: local mode parses nothing object-side, so it cannot refuse.
    let config = from_env(&config_test_env(&[
        ("PLAINBASE_S3_ENDPOINT", "https://x.example.com"),
        ("PLAINBASE_S3_PATH_STYLE", "definitely-not-a-bool"),
    ]))?;
    assert_eq!(config.storage.backend, StorageBackend::Local);
    assert_eq!(
        config.storage.ignored_object_keys,
        ["PLAINBASE_S3_ENDPOINT", "PLAINBASE_S3_PATH_STYLE"]
    );
    assert_eq!(
        ConfigValuePolicy::storage_warnings(&config),
        [
            "storage.backend=local ignores the configured object-storage key(s): PLAINBASE_S3_ENDPOINT, \
             PLAINBASE_S3_PATH_STYLE (set storage.backend=object to use them)"
        ]
    );
    Ok(())
}

#[test]
fn valid_local_mode_object_keys_remain_ignored_and_are_recorded_by_their_source() -> TestResult {
    let data = with_data_dir(Some(
        "[storage.object]\nendpoint = \"https://acct.example.com\"\nbucket = \"docs\"\n\
         region = \"auto\"\nprefix = \"team/docs\"\npathStyle = true\npollSeconds = 30\n",
    ))?;
    let config = from_env_and_file(&data.env)?;
    assert_eq!(config.storage.backend, StorageBackend::Local);
    assert_eq!(
        config.storage.ignored_object_keys,
        [
            "storage.object.endpoint",
            "storage.object.bucket",
            "storage.object.region",
            "storage.object.prefix",
            "storage.object.pathStyle",
            "storage.object.pollSeconds",
        ]
    );
    assert_eq!(
        ConfigValuePolicy::storage_warnings(&config),
        [
            "storage.backend=local ignores the configured object-storage key(s): \
             storage.object.endpoint, storage.object.bucket, storage.object.region, storage.object.prefix, \
             storage.object.pathStyle, storage.object.pollSeconds (set storage.backend=object to use them)"
        ]
    );
    Ok(())
}

#[test]
fn credentials_present_in_local_mode_are_ignored_silently_never_named_no_warning() -> TestResult {
    let config = from_env(&config_test_env(&[
        ("PLAINBASE_S3_ACCESS_KEY_ID", "k"),
        ("PLAINBASE_S3_SECRET_ACCESS_KEY", "s"),
    ]))?;
    assert!(config.storage.ignored_object_keys.is_empty());
    assert!(ConfigValuePolicy::storage_warnings(&config).is_empty());
    Ok(())
}

#[test]
fn file_side_storage_object_keys_in_local_mode_are_tracked_by_their_hocon_path() -> TestResult {
    let data = with_data_dir(Some("[storage.object]\nbucket = \"docs\"\n"))?;
    assert_eq!(
        from_env_and_file(&data.env)?.storage.ignored_object_keys,
        ["storage.object.bucket"]
    );
    Ok(())
}

#[test]
fn content_dir_source_tracks_env_over_file_over_default_q10() -> TestResult {
    assert_eq!(
        from_env(&config_test_env(&[("CONTENT_DIR", "/tmp/pb-env-tree")]))?.content_dir_source,
        ConfigSource::Env
    );
    let data = with_data_dir(Some("contentDir = \"/tmp/pb-file-tree\""))?;
    assert_eq!(
        from_env_and_file(&data.env)?.content_dir_source,
        ConfigSource::File
    );
    assert_eq!(
        from_env_and_file(&with(&data.env, &[("CONTENT_DIR", "/tmp/pb-env-tree")]))?
            .content_dir_source,
        ConfigSource::Env
    );
    assert_eq!(
        from_env(&config_test_env(&[]))?.content_dir_source,
        ConfigSource::Default
    );
    Ok(())
}

#[test]
fn object_mode_warns_when_content_dir_was_explicitly_set_stays_silent_on_the_default() -> TestResult
{
    let warnings = ConfigValuePolicy::storage_warnings(&from_env(&object_env(&[(
        "CONTENT_DIR",
        "/tmp/pb-tree",
    )]))?);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("CONTENT_DIR"), "{warnings:?}");
    assert!(ConfigValuePolicy::storage_warnings(&from_env(&object_env(&[]))?).is_empty());
    Ok(())
}

#[test]
fn an_http_object_endpoint_is_refused_cleartext_sig_v4_unless_the_insecure_override_is_set()
-> TestResult {
    let failure = from_env(&object_env(&[(
        "PLAINBASE_S3_ENDPOINT",
        "http://acct.example.com",
    )]))
    .err()
    .ok_or("a cleartext endpoint must refuse")?;
    assert!(failure.to_string().contains("must be https"), "{failure}");
    // The same PLAINBASE_INSECURE_HTTP override the bind guard honors relaxes it, for a loopback test proxy.
    assert_eq!(
        from_env(&object_env(&[
            ("PLAINBASE_S3_ENDPOINT", "http://acct.example.com"),
            ("PLAINBASE_INSECURE_HTTP", "1"),
        ]))?
        .storage
        .endpoint
        .as_deref(),
        Some("http://acct.example.com")
    );
    // https is always accepted.
    assert_eq!(
        from_env(&object_env(&[]))?.storage.endpoint.as_deref(),
        Some("https://acct.r2.cloudflarestorage.com")
    );
    Ok(())
}

#[test]
fn require_content_dir_in_object_mode_ignores_the_directory_and_validates_the_q9_matrix_instead()
-> TestResult {
    // A CONTENT_DIR that does not exist must not fail in object mode, where it is ignored...
    ConfigBootInspector::require_content_dir(&from_env(&object_env(&[(
        "CONTENT_DIR",
        "/definitely/not/here",
    )]))?)?;
    // ...while a directly constructed object config missing its required keys is checked again here.
    let content_dir = PathBuf::from("/tmp");
    let storage = StorageConfig {
        backend: StorageBackend::Object,
        ..StorageConfig::default()
    };
    let bare = PlainbaseConfig {
        roots: Arc::new(RootsConfig::synthesized(&content_dir, &storage)),
        storage,
        ..PlainbaseConfig::new(
            content_dir.clone(),
            PathBuf::from("/tmp/pb-data"),
            "127.0.0.1".to_owned(),
            PlainbaseConfig::DEFAULT_PORT,
        )
    };
    let failure = ConfigBootInspector::require_content_dir(&bare)
        .err()
        .ok_or("an object config without its keys must refuse")?;
    assert!(
        failure.to_string().contains("storage.object.endpoint"),
        "{failure}"
    );
    Ok(())
}

// The MCP DNS-rebinding allowlists fail closed to the bind host: never empty, never a wildcard.

#[test]
fn no_mcp_keys_mcp_host_allowlist_defaults_to_the_bind_host_not_empty_not_a_wildcard() -> TestResult
{
    let allowlist = TransportSecurityPolicy::derive(&from_env(&config_test_env(&[(
        "PLAINBASE_HOST",
        "127.0.0.1",
    )]))?)
    .effective_mcp_hosts;
    assert!(!allowlist.is_empty());
    assert!(
        allowlist.iter().any(|host| host == "127.0.0.1"),
        "{allowlist:?}"
    );
    assert!(
        !allowlist
            .iter()
            .any(|host| host == "*" || host == "0.0.0.0"),
        "{allowlist:?}"
    );
    Ok(())
}

#[test]
fn a_non_loopback_bind_defaults_the_mcp_host_allowlist_to_that_bind_host_loopback_still_no_wildcard()
-> TestResult {
    let allowlist = TransportSecurityPolicy::derive(&from_env(&config_test_env(&[(
        "PLAINBASE_HOST",
        "docs.example.com",
    )]))?)
    .effective_mcp_hosts;
    assert!(
        allowlist.iter().any(|host| host == "docs.example.com"),
        "{allowlist:?}"
    );
    assert!(
        !allowlist
            .iter()
            .any(|host| host == "*" || host == "0.0.0.0"),
        "{allowlist:?}"
    );
    Ok(())
}

#[test]
fn an_explicit_plainbase_mcp_allowed_hosts_overrides_the_default() -> TestResult {
    let config = from_env(&config_test_env(&[(
        "PLAINBASE_MCP_ALLOWED_HOSTS",
        "docs.example.com, proxy.example.com",
    )]))?;
    assert_eq!(
        config.auth.mcp_allowed_hosts,
        ["docs.example.com", "proxy.example.com"]
    );
    let effective = TransportSecurityPolicy::derive(&config).effective_mcp_hosts;
    assert!(
        effective.iter().any(|host| host == "docs.example.com"),
        "{effective:?}"
    );
    Ok(())
}

#[test]
fn no_mcp_keys_mcp_origin_allowlist_defaults_to_the_bind_host_origins_not_empty_not_a_wildcard()
-> TestResult {
    let allowlist = TransportSecurityPolicy::derive(&from_env(&config_test_env(&[(
        "PLAINBASE_HOST",
        "127.0.0.1",
    )]))?)
    .effective_mcp_origins;
    assert!(!allowlist.is_empty());
    assert!(
        !allowlist.iter().any(|origin| origin == "*"),
        "{allowlist:?}"
    );
    Ok(())
}

#[test]
fn an_explicit_plainbase_mcp_allowed_origins_overrides_the_default() -> TestResult {
    let config = from_env(&config_test_env(&[(
        "PLAINBASE_MCP_ALLOWED_ORIGINS",
        "https://docs.example.com, https://proxy.example.com",
    )]))?;
    assert_eq!(
        config.auth.mcp_allowed_origins,
        ["https://docs.example.com", "https://proxy.example.com"]
    );
    let effective = TransportSecurityPolicy::derive(&config).effective_mcp_origins;
    assert!(
        effective
            .iter()
            .any(|origin| origin == "https://docs.example.com"),
        "{effective:?}"
    );
    Ok(())
}
