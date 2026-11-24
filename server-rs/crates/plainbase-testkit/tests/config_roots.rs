//! Port of `server/src/test/kotlin/com/plainbase/frameworks/config/RootsConfigTest.kt`.
//!
//! The `[roots]` parse layer through the real disk loader: the table grammar, document-order ranking,
//! every parse-time refusal (each naming the offending entry), the roots warnings, and the synthesis that
//! keeps a configuration without a roots table serving from CONTENT_DIR.
//!
//! Also ports the configuration cases of
//! `server/src/test/kotlin/com/plainbase/frameworks/config/RootRankStabilityTest.kt`: root rank across the
//! operator and managed files.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_config::{
    ConfigBootInspector, ConfigLoadError, ConfigLoader, ConfigSource, DecoderInputError,
    ManagedRootsFile, PlainbaseConfig, RootsOrigin, StorageBackend, StorageConfig,
};
use plainbase_domain::content::TreePath;
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, RootRegistry};
use plainbase_fs::{IgnoreRules, local_content_path_policy};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

/// A fresh data directory whose path is the only environment input until a test adds more.
struct DataDir {
    dir: TempDir,
    env: IndexMap<String, String>,
}

impl DataDir {
    /// Writes `conf` as the operator file; `None` leaves the directory without one.
    fn new(conf: Option<&str>) -> TestResult<Self> {
        let dir = tempfile::tempdir()?;
        if let Some(conf) = conf {
            fs::write(dir.path().join("plainbase.toml"), conf)?;
        }
        let path = dir
            .path()
            .to_str()
            .ok_or("temporary directory path is not UTF-8")?;
        let env = IndexMap::from([("DATA_DIR".to_owned(), path.to_owned())]);
        Ok(Self { dir, env })
    }

    fn with_env(mut self, pairs: &[(&str, &str)]) -> Self {
        self.env.extend(
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        self
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn load(&self) -> Result<PlainbaseConfig, ConfigLoadError> {
        ConfigLoader::from_env_and_file(&self.env, self.path(), self.path())
    }

    /// The decoder's refusal. Any other outcome, a TOML syntax error included, fails the test.
    fn refusal(&self) -> TestResult<DecoderInputError> {
        match self.load() {
            Ok(_) => Err("expected a refusal".into()),
            Err(ConfigLoadError::Decode(error)) => Ok(error),
            Err(other) => Err(format!("expected a decoder refusal, got: {other}").into()),
        }
    }
}

/// Loads `conf` as the operator file of a fresh data directory whose path is the only environment input.
fn load(conf: &str) -> TestResult<Result<PlainbaseConfig, ConfigLoadError>> {
    Ok(DataDir::new(Some(conf))?.load())
}

fn refusal(conf: &str) -> TestResult<DecoderInputError> {
    DataDir::new(Some(conf))?
        .refusal()
        .map_err(|error| format!("{conf:?}: {error}").into())
}

/// Environment-only inputs. Environment-only loading never opens this DATA_DIR.
fn config_test_env(overrides: &[(&str, &str)]) -> IndexMap<String, String> {
    [("DATA_DIR", "/plainbase-config-test-unused")]
        .iter()
        .chain(overrides)
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn names(config: &PlainbaseConfig) -> Vec<&str> {
    config
        .roots
        .list()
        .iter()
        .map(|root| root.name.value())
        .collect()
}

fn local(name: &str, path: &str, editable: bool, history: HistoryMode) -> TestResult<Root> {
    Ok(Root::new(
        RootName::require(name)?,
        RootBackend::Local {
            path: PathBuf::from(path),
        },
        editable,
        history,
    ))
}

// --- table parsing ---------------------------------------------------------------------------------

#[test]
fn a_full_block_round_trips_names_normalized_absolute_paths_explicit_and_defaulted_knobs()
-> TestResult {
    let config = load(
        r#"
[roots]
docs    = { path = "/roots/sub/../docs" }
memoria = { path = "/roots/memoria", history = "NaTiVe" }
notes   = { path = "/roots/notes", editable = true }
"#,
    )??;
    let roots = &config.roots;
    assert_eq!(roots.origin, RootsOrigin::Explicit);
    assert_eq!(
        roots.list(),
        [
            local("docs", "/roots/docs", true, HistoryMode::Auto)?,
            local("memoria", "/roots/memoria", false, HistoryMode::Native)?,
            local("notes", "/roots/notes", true, HistoryMode::Off)?,
        ]
    );
    assert_eq!(roots.primary(), &roots.list()[0]);
    Ok(())
}

#[test]
fn entries_parse_in_origin_line_order_not_hocon_iteration_order_d7() -> TestResult {
    let config = load(
        r#"
[roots]
zeta  = { path = "/roots/z" }
docs  = { path = "/roots/m" }
alpha = { path = "/roots/a" }
"#,
    )??;
    assert_eq!(names(&config), ["zeta", "docs", "alpha"]);
    Ok(())
}

#[test]
fn root_presentation_and_membership_settings_parse_with_omission_distinct_from_an_empty_include_list()
-> TestResult {
    let nfd_cafe = "cafe\u{301}";
    let nfc_cafe = "caf\u{e9}";
    let config = load(&format!(
        r#"
[roots.docs]
path = "/roots/docs"

[roots.project]
path = "/roots/project"
displayName = "  Plainbase 文档  "
includes = ["docs/**", "{nfd_cafe}/**"]
excludes = ["docs/private/**"]

[roots.project.folderLabels]
".crew" = "Planning"
"{nfd_cafe}/guides" = "Guides"

[roots.empty]
path = "/roots/empty"
includes = []
"#
    ))??;
    let root = |name: &str| {
        config
            .roots
            .list()
            .iter()
            .find(|root| root.name.value() == name)
            .ok_or(format!("no root named {name}"))
    };
    assert_eq!(root("docs")?.includes, None);
    assert_eq!(root("empty")?.includes, Some(Vec::new()));
    let project = root("project")?;
    assert_eq!(project.display_name.as_deref(), Some("Plainbase 文档"));
    assert_eq!(
        project.includes,
        Some(vec!["docs/**".to_owned(), format!("{nfc_cafe}/**")])
    );
    assert_eq!(project.excludes, ["docs/private/**"]);
    assert_eq!(
        project.folder_labels,
        IndexMap::from([
            (".crew".to_owned(), "Planning".to_owned()),
            (format!("{nfc_cafe}/guides"), "Guides".to_owned()),
        ])
    );
    Ok(())
}

#[test]
fn invalid_display_text_and_root_relative_glob_shapes_fail_during_config_load() -> TestResult {
    use DecoderInputError::*;

    const DISPLAY: &str = "roots.docs.displayName";
    const FIRST: &str = "roots.docs.includes[0]";
    type IsExpected = fn(&DecoderInputError) -> bool;
    let cases: [(&str, IsExpected); 7] = [
        (
            r#"displayName = "bad\tlabel""#,
            |error| matches!(error, DisplayNameControls(key) if key == DISPLAY),
        ),
        (
            r#"displayName = "   ""#,
            |error| matches!(error, BlankDisplayName(key) if key == DISPLAY),
        ),
        (
            r#"includes = [""]"#,
            |error| matches!(error, EmptyRootGlob(key) if key == FIRST),
        ),
        (
            r#"includes = ["/absolute/**"]"#,
            |error| matches!(error, AbsoluteRootGlob { key, .. } if key == FIRST),
        ),
        (
            r#"includes = ["parent/../escape/**"]"#,
            |error| matches!(error, RootGlobTraversal { key, .. } if key == FIRST),
        ),
        (
            r#"includes = ["trailing/"]"#,
            |error| matches!(error, AbsoluteRootGlob { key, .. } if key == FIRST),
        ),
        (
            r#"includes = ["bad\\path/**"]"#,
            |error| matches!(error, BackslashInRootGlob { key, raw } if key == FIRST && raw == "bad\\path/**"),
        ),
    ];
    for (setting, expected) in cases {
        let error = refusal(&format!(
            "[roots.docs]\npath = \"/roots/docs\"\n{setting}\n"
        ))?;
        assert!(expected(&error), "{setting}: {error}");
    }
    Ok(())
}

#[test]
fn includes_exposing_the_reserved_directory_are_refused() -> TestResult {
    for include in [
        ".plainbase/**",
        ".PLAINBASE/**",
        ".plainbase",
        ".Plainbase/x.md",
    ] {
        let error = refusal(&format!(
            "[roots.docs]\npath = \"/roots/docs\"\nincludes = [\"{include}\"]\n"
        ))?;
        assert!(
            matches!(&error, DecoderInputError::ReservedRootGlobPrefix { raw, .. } if raw == include),
            "{include}: {error}"
        );
        let message = error.to_string();
        assert!(message.contains("roots.docs.includes[0]"), "{message}");
        assert!(
            message.contains("reserved .plainbase directory"),
            "{message}"
        );
    }
    Ok(())
}

#[test]
fn reserved_directory_excludes_and_near_names_are_legal() -> TestResult {
    let config = load(
        "[roots.docs]\npath = \"/roots/docs\"\nexcludes = [\".plainbase/**\", \".PLAINBASE\"]\n",
    )??;
    assert_eq!(
        config.roots.primary().excludes,
        [".plainbase/**", ".PLAINBASE"]
    );

    let config = load(
        "[roots.docs]\npath = \"/roots/docs\"\n\
         includes = [\".plain*/**\", \".plainbase-notes/**\", \"docs/.plainbase/**\"]\n",
    )??;
    let policy = local_content_path_policy(
        config.roots.primary(),
        Path::new("/roots/docs"),
        &IgnoreRules::default(),
        &[],
    )?;
    assert!(policy.allows_file(&TreePath::require("docs/.plainbase/a.md")?));
    Ok(())
}

#[test]
fn brace_and_bracket_globs_load_and_never_expose_the_reserved_directory() -> TestResult {
    let config = load(
        "[roots.docs]\npath = \"/roots/docs\"\nincludes = [\"{.plainbase,docs}/**\", \"[.]plainbase/**\"]\n",
    )??;
    let policy = local_content_path_policy(
        config.roots.primary(),
        Path::new("/roots/docs"),
        &IgnoreRules::default(),
        &[],
    )?;
    assert!(!policy.allows_file(&TreePath::require(
        ".plainbase/discussions/x/discussion.md"
    )?));
    Ok(())
}

// --- parse-time refusals (each names the offending entry) ------------------------------------------

#[test]
fn an_invalid_slug_key_fails_naming_the_key_and_the_rule() -> TestResult {
    let error =
        refusal("[roots.docs]\npath = \"/roots/m\"\n\n[roots.Bad_Name]\npath = \"/roots/b\"\n")?;
    assert!(
        matches!(&error, DecoderInputError::InvalidRootName(key) if key == "Bad_Name"),
        "{error}"
    );
    let message = error.to_string();
    assert!(message.contains("roots.Bad_Name"), "{message}");
    assert!(message.contains("[a-z][a-z0-9]*(-[a-z0-9]+)*"), "{message}");
    Ok(())
}

#[test]
fn a_reserved_segment_fails_naming_the_key_even_though_it_is_a_legal_slug() -> TestResult {
    // `api` is a legal slug, so only the reserved list refuses it and the message has to say that rather than
    // repeat the grammar. The fixture declares docs so a missing primary is never the refusal: that message
    // also says "reserved", so the variant is checked as well.
    let error = refusal("[roots.docs]\npath = \"/roots/m\"\n\n[roots.api]\npath = \"/roots/a\"\n")?;
    assert!(
        matches!(&error, DecoderInputError::ReservedRootName(key) if key == "api"),
        "{error}"
    );
    let message = error.to_string();
    assert!(message.contains("roots.api"), "{message}");
    assert!(message.contains("reserved"), "{message}");
    Ok(())
}

#[test]
fn a_page_id_shaped_root_key_fails_with_the_permalink_ambiguity_message() -> TestResult {
    let hex32 = "a".repeat(32);
    let error = refusal(&format!(
        "[roots.docs]\npath = \"/roots/m\"\n\n[roots.{hex32}]\npath = \"/roots/b\"\n"
    ))?;
    assert!(
        matches!(&error, DecoderInputError::PageIdRootName(key) if *key == hex32),
        "{error}"
    );
    assert!(error.to_string().contains("look like a page id"), "{error}");
    Ok(())
}

#[test]
fn a_block_without_a_main_root_fails_naming_the_required_primary() -> TestResult {
    let error = refusal("[roots.extra]\npath = \"/roots/e\"\n")?;
    assert!(
        matches!(error, DecoderInputError::MissingDeclaredPrimary),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("must declare a root named 'docs'"),
        "{error}"
    );
    Ok(())
}

#[test]
fn an_empty_roots_block_fails_the_required_main_rule() -> TestResult {
    let error = refusal("[roots]\n")?;
    assert!(
        matches!(error, DecoderInputError::MissingDeclaredPrimary),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("must declare a root named 'docs'"),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_missing_path_fails_naming_the_entry() -> TestResult {
    let error = refusal("[roots.docs]\neditable = true\n")?;
    assert!(
        matches!(&error, DecoderInputError::MissingRootPath(key) if key == "docs"),
        "{error}"
    );
    assert!(
        error.to_string().contains("roots.docs.path is required"),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_blank_or_whitespace_path_fails_naming_the_entry_path_of_of_a_blank_resolves_to_the_working_directory()
-> TestResult {
    for conf in [
        "[roots.docs]\npath = \"\"\n",
        "[roots.docs]\npath = \"   \"\n",
    ] {
        let error = refusal(conf)?;
        assert!(
            matches!(&error, DecoderInputError::MissingRootPath(key) if key == "docs"),
            "{conf:?}: {error}"
        );
        assert!(
            error
                .to_string()
                .contains("roots.docs.path is required and must be a non-blank directory path"),
            "{conf:?}: {error}"
        );
    }
    Ok(())
}

#[test]
fn a_non_local_backend_fails_naming_the_entry_on_main_and_on_an_extra_alike() -> TestResult {
    let error = refusal("[roots.docs]\npath = \"/roots/m\"\nbackend = \"object\"\n")?;
    assert!(
        matches!(&error, DecoderInputError::UnknownRootBackend { key, backend } if key == "docs" && backend == "object"),
        "{error}"
    );
    assert!(
        error.to_string().contains("roots.docs.backend 'object'"),
        "{error}"
    );

    let error = refusal(
        "[roots.docs]\npath = \"/roots/m\"\n\n[roots.extra]\npath = \"/roots/e\"\nbackend = \"s3\"\n",
    )?;
    assert!(
        matches!(&error, DecoderInputError::UnknownRootBackend { key, backend } if key == "extra" && backend == "s3"),
        "{error}"
    );
    assert!(
        error.to_string().contains("roots.extra.backend 's3'"),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_non_object_entry_fails_telling_the_operator_the_block_shape() -> TestResult {
    let error = refusal("[roots]\ndocs = \"/roots/m\"\n")?;
    assert!(
        matches!(&error, DecoderInputError::RootEntryNotTable { key, found } if key == "docs" && *found == "STRING"),
        "{error}"
    );
    assert!(
        error.to_string().contains("roots.docs must be a block"),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_bad_editable_value_fails_naming_the_full_key() -> TestResult {
    // A file value must already have its setting's TOML type, so a quoted word is a type refusal naming the full
    // key rather than a failed boolean parse. Unquoted, the word would not be TOML at all.
    let error = refusal("[roots.docs]\npath = \"/roots/m\"\neditable = \"maybe\"\n")?;
    assert!(
        matches!(&error, DecoderInputError::WrongType { path, found, expected, .. }
            if path == "roots.docs.editable" && found == "STRING" && *expected == "BOOLEAN"),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("roots.docs.editable has type STRING rather than BOOLEAN"),
        "{error}"
    );
    Ok(())
}

#[test]
fn a_bad_history_value_fails_naming_the_full_key_and_the_legal_values() -> TestResult {
    let error = refusal("[roots.docs]\npath = \"/roots/m\"\nhistory = \"sometimes\"\n")?;
    assert!(
        matches!(&error, DecoderInputError::UnknownHistoryMode { key, token } if key == "docs" && token == "sometimes"),
        "{error}"
    );
    let message = error.to_string();
    assert!(
        message.contains("roots.docs.history 'sometimes'"),
        "{message}"
    );
    assert!(message.contains("off, auto, native"), "{message}");
    Ok(())
}

#[test]
fn explicit_main_history_and_the_legacy_git_switch_cannot_contradict_each_other() -> TestResult {
    for (history, git_enabled, expected) in [
        ("native", false, "history = native and git.enabled = false"),
        ("off", true, "history = off and git.enabled = true"),
    ] {
        let error = refusal(&format!(
            "[roots.docs]\npath = \"/roots/m\"\nhistory = \"{history}\"\n\n[git]\nenabled = {git_enabled}\n"
        ))?;
        assert!(
            matches!(
                error,
                DecoderInputError::NativeHistoryWithGitDisabled
                    | DecoderInputError::OffHistoryWithGitEnabled
            ),
            "{error}"
        );
        assert!(error.to_string().contains(expected), "{error}");
    }
    Ok(())
}

#[test]
fn an_explicit_roots_block_combined_with_storage_backend_object_is_a_boot_error_d10() -> TestResult
{
    let error = DataDir::new(Some("[roots.docs]\npath = \"/roots/m\"\n"))?
        .with_env(&[
            ("PLAINBASE_STORAGE_BACKEND", "object"),
            ("PLAINBASE_S3_ENDPOINT", "https://acct.example.com"),
            ("PLAINBASE_S3_BUCKET", "docs"),
            ("PLAINBASE_S3_ACCESS_KEY_ID", "k"),
            ("PLAINBASE_S3_SECRET_ACCESS_KEY", "s"),
        ])
        .refusal()?;
    assert!(
        matches!(error, DecoderInputError::RootsWithObjectStorage),
        "{error}"
    );
    assert!(
        error
            .to_string()
            .contains("[roots] cannot be combined with storage.backend=object"),
        "{error}"
    );
    Ok(())
}

// --- warnings --------------------------------------------------------------------------------------

#[test]
fn an_explicit_block_with_an_explicitly_set_content_dir_warns_that_the_legacy_key_is_ignored_d11()
-> TestResult {
    let data = DataDir::new(Some("[roots.docs]\npath = \"/roots/m\"\n"))?
        .with_env(&[("CONTENT_DIR", "/roots/legacy")]);
    let config = data.load()?;
    let warnings = ConfigBootInspector::roots_warnings(&config)?;
    assert!(
        warnings
            .iter()
            .any(|warning| warning.contains("CONTENT_DIR") && warning.contains("ignored")),
        "{warnings:?}"
    );
    assert_eq!(config.main_content_root(), Path::new("/roots/m"));
    Ok(())
}

#[test]
fn the_c1_unserved_extras_warning_is_retired_extras_are_served_now_so_warning_about_them_would_be_a_lie()
-> TestResult {
    let data = DataDir::new(Some(
        "[roots.docs]\npath = \"/roots/m\"\n\n[roots.memoria]\npath = \"/roots/mem\"\n\n[roots.notes]\npath = \"/roots/n\"\n",
    ))?;
    let warnings = ConfigBootInspector::roots_warnings(&data.load()?)?;
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("only main is served")),
        "{warnings:?}"
    );
    Ok(())
}

#[test]
fn a_synthesized_legacy_config_emits_no_roots_warnings_even_with_content_dir_set() -> TestResult {
    let data = DataDir::new(None)?.with_env(&[("CONTENT_DIR", "/roots/legacy")]);
    assert_eq!(
        ConfigBootInspector::roots_warnings(&data.load()?)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[test]
fn the_c1_dormant_knob_warning_is_retired_editable_history_are_enforced_now() -> TestResult {
    let data = DataDir::new(Some(
        "[roots.docs]\npath = \"/roots/m\"\neditable = false\n",
    ))?;
    let warnings = ConfigBootInspector::roots_warnings(&data.load()?)?;
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.contains("not yet enforced")),
        "{warnings:?}"
    );
    Ok(())
}

// --- synthesis without a roots table, and main_content_root's equal-value rule ---------------------

#[test]
fn a_content_dir_only_config_synthesizes_main_identically_via_env_and_via_the_file_key()
-> TestResult {
    let expected = [local("docs", "/roots/docs", true, HistoryMode::Auto)?];
    let via_env = DataDir::new(None)?
        .with_env(&[("CONTENT_DIR", "/roots/docs")])
        .load()?;
    let via_file = DataDir::new(Some("contentDir = \"/roots/docs\"\n"))?.load()?;
    for config in [via_env, via_file] {
        assert_eq!(config.roots.origin, RootsOrigin::Synthesized);
        assert_eq!(config.roots.list(), expected);
    }
    Ok(())
}

#[test]
fn a_legacy_env_only_config_equals_the_hand_built_expected_config_field_for_field() -> TestResult {
    let data = DataDir::new(None)?.with_env(&[("CONTENT_DIR", "/roots/docs")]);
    let mut expected = PlainbaseConfig::new(
        PathBuf::from("/roots/docs"),
        data.path().to_owned(),
        PlainbaseConfig::DEFAULT_HOST.to_owned(),
        PlainbaseConfig::DEFAULT_PORT,
    );
    expected.content_dir_source = ConfigSource::Env;
    assert_eq!(data.load()?, expected);
    Ok(())
}

#[test]
fn object_mode_synthesis_carries_the_bucket_descriptor_and_falls_back_to_content_dir_for_the_local_seams()
-> TestResult {
    let config = ConfigLoader::from_env(
        &config_test_env(&[
            ("CONTENT_DIR", "/roots/ignored"),
            ("PLAINBASE_STORAGE_BACKEND", "object"),
            ("PLAINBASE_S3_ENDPOINT", "https://acct.example.com"),
            ("PLAINBASE_S3_BUCKET", "docs"),
            ("PLAINBASE_S3_PREFIX", "corp"),
            ("PLAINBASE_S3_ACCESS_KEY_ID", "k"),
            ("PLAINBASE_S3_SECRET_ACCESS_KEY", "s"),
        ]),
        Path::new("/"),
    )?;
    assert_eq!(config.roots.origin, RootsOrigin::Synthesized);
    assert_eq!(
        config.roots.primary().backend,
        RootBackend::Object {
            bucket: "docs".to_owned(),
            prefix: "corp".to_owned(),
        }
    );
    assert_eq!(config.roots.primary().local_path(), None);
    assert_eq!(config.main_content_root(), config.content_dir.as_path());
    Ok(())
}

#[test]
fn main_content_root_equals_content_dir_for_local_synthesis_and_roots_main_path_for_an_explicit_block()
-> TestResult {
    let config = DataDir::new(None)?
        .with_env(&[("CONTENT_DIR", "/roots/docs")])
        .load()?;
    assert_eq!(config.main_content_root(), config.content_dir.as_path());
    let config = DataDir::new(Some("[roots.docs]\npath = \"/roots/elsewhere\"\n"))?.load()?;
    assert_eq!(config.main_content_root(), Path::new("/roots/elsewhere"));
    Ok(())
}

#[test]
fn copy_storage_object_keeps_the_stale_synthesized_main_but_main_content_root_still_equals_content_dir()
-> TestResult {
    // Roots are synthesized only when a configuration is built, so a struct update that switches storage keeps
    // the old local primary. This pins the equal-value rule that keeps such updated test configurations correct.
    let config = ConfigLoader::from_env(&config_test_env(&[]), Path::new("/"))?;
    let copied = PlainbaseConfig {
        storage: StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some("https://acct.example.com".to_owned()),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        },
        ..config
    };
    assert_eq!(copied.main_content_root(), copied.content_dir.as_path());
    Ok(())
}

// --- discussion topology ---------------------------------------------------------------------------

#[test]
fn discussion_configuration_is_default_on_and_independent_for_each_root() -> TestResult {
    let with_extra = |value: &str| {
        format!(
            "[roots.docs]\npath = \"/roots/docs\"\n\n\
             [roots.extra]\npath = \"/roots/extra\"\neditable = true\ndiscussionsEnabled = {value}\n"
        )
    };
    for (value, expected) in [("true", true), ("false", false)] {
        let config = load(&with_extra(value))??;
        assert!(config.roots.primary().discussions_enabled, "{value}");
        let extras: Vec<_> = config.roots.extras().collect();
        let [extra] = extras.as_slice() else {
            return Err(format!("expected one extra root, got {}", extras.len()).into());
        };
        assert_eq!(extra.discussions_enabled, expected, "{value}");
        assert_eq!(extra.supports_discussions(), expected, "{value}");
    }
    // A file value must be a TOML boolean, so the numeric and quoted spellings the JVM server accepted are
    // type refusals naming the full key.
    for (value, found) in [
        ("1", "INTEGER"),
        ("0", "INTEGER"),
        ("\" TrUe \"", "STRING"),
        ("\" FaLsE \"", "STRING"),
    ] {
        let error = refusal(&with_extra(value))?;
        assert!(
            matches!(&error, DecoderInputError::WrongType { path, found: actual, expected, .. }
                if path == "roots.extra.discussionsEnabled" && actual == found && *expected == "BOOLEAN"),
            "{value}: {error}"
        );
    }

    assert!(
        DataDir::new(None)?
            .load()?
            .roots
            .primary()
            .discussions_enabled
    );
    let config = load("[roots.docs]\npath = \"/roots/docs\"\ndiscussionsEnabled = false\n")??;
    assert!(!config.roots.primary().discussions_enabled);
    let error = refusal("[roots.docs]\npath = \"/roots/docs\"\ndiscussionsEnabled = \"yes\"\n")?;
    assert!(
        matches!(&error, DecoderInputError::WrongType { path, .. } if path == "roots.docs.discussionsEnabled"),
        "{error}"
    );
    assert!(
        error.to_string().contains("roots.docs.discussionsEnabled"),
        "{error}"
    );

    let docs = local("docs", "/roots/docs", true, HistoryMode::Off)?;
    assert!(docs.supports_discussions());
    assert!(
        !Root {
            editable: false,
            ..docs.clone()
        }
        .supports_discussions()
    );
    assert!(
        !Root {
            backend: RootBackend::Object {
                bucket: "bucket".to_owned(),
                prefix: String::new(),
            },
            ..docs
        }
        .supports_discussions()
    );
    Ok(())
}

// --- root rank stability ---------------------------------------------------------------------------
//
// Root rank is the operator's declared source precedence, lowest index first: which root a pass reads
// before another, and the order candidates are offered in when a bare page id has several holders. It no
// longer decides which root keeps a permalink, since the same id in two roots is two legitimate pages. A wrong
// rank still produces no error and no log line, which is why it is pinned here:
//
// Adding or removing a managed root never changes the relative rank of any other root. A newly added root
// ranks last, so it never outranks an incumbent. A hand-declared root outranks every managed root, and docs
// keeps the rank its own declaration gave it.
//
// There are two ways to break it. Hoisting the primary to rank 0 demotes every root an operator declared ahead
// of it on purpose. Sorting by line number across both files lets a managed root near the top of roots.toml
// outrank a hand-declared root further down plainbase.toml, and is not even stable: adding a root rewrites
// roots.toml and shifts the lines of roots nobody touched.

/// Loads the given operator and managed files, with CONTENT_DIR supplying the primary when no table declares it.
fn load_files(operator: Option<&str>, managed: Option<&str>) -> TestResult<PlainbaseConfig> {
    let data = DataDir::new(operator)?.with_env(&[("CONTENT_DIR", "/roots/docs")]);
    if let Some(managed) = managed {
        fs::write(
            data.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE),
            managed,
        )?;
    }
    Ok(data.load()?)
}

fn rank(config: &PlainbaseConfig, name: &str) -> TestResult<usize> {
    RootRegistry::of(config.roots.list().to_vec())?
        .rank(&RootName::require(name)?)
        .ok_or_else(|| format!("no root named {name}").into())
}

fn managed_root(name: &str) -> TestResult<Root> {
    local(name, &format!("/roots/{name}"), false, HistoryMode::Off)
}

// zeta is declared before docs, so document order, not the names, puts zeta first.
const ZETA_THEN_DOCS: &str =
    "[roots]\nzeta = { path = \"/roots/z\" }\ndocs = { path = \"/roots/m\" }\n";

#[test]
fn a_main_keeps_its_declared_rank_when_roots_conf_extras_merge_it_is_never_hoisted_to_0()
-> TestResult {
    // The assertion this rule exists for. Putting the primary ahead of the extras would give
    // [docs, zeta, alpha] and rank 0. The single-file order pin in this file,
    // `entries_parse_in_origin_line_order_not_hocon_iteration_order_d7`, fails under that hoist too.
    let config = load_files(
        Some(ZETA_THEN_DOCS),
        Some("[roots.alpha]\npath = \"/roots/a\"\n"),
    )?;
    assert_eq!(names(&config), ["zeta", "docs", "alpha"]);
    // Not 0: the primary accessor finds docs, it never promotes it.
    assert_eq!(rank(&config, "docs")?, 1);
    assert_eq!(rank(&config, "zeta")?, 0);
    Ok(())
}

#[test]
fn b_a_hand_declared_root_at_a_high_line_number_still_outranks_a_cli_added_root_at_a_low_one()
-> TestResult {
    // A sort by line number across both files gets this backwards: zebra sits deep in plainbase.toml while notes
    // sits at the top of roots.toml, so that sort would rank the managed notes first. Order is compared within a
    // file and never across files.
    let config = load_files(
        Some(
            "# a comment\n# another comment\n# and another\n# and another\n# and another\n\
             [roots]\ndocs  = { path = \"/roots/m\" }\nzebra = { path = \"/roots/zebra\" }\n",
        ),
        Some("[roots]\nnotes = { path = \"/roots/notes\" }\n"),
    )?;
    assert_eq!(names(&config), ["docs", "zebra", "notes"]);
    assert!(rank(&config, "zebra")? < rank(&config, "notes")?);
    Ok(())
}

#[test]
fn c_adding_a_root_leaves_the_relative_rank_of_every_existing_root_unchanged_and_the_newcomer_lands_last()
-> TestResult {
    // The managed files come from the real writer, not hand-written text: the writer keeps the roots in the order
    // it is given, so a hand-written fixture would test the fixture. Adding a root appends it last; aardvark sorts
    // first alphabetically, which a broken sort would key on, and it must still land last.
    let before = ManagedRootsFile::serialize(&[managed_root("alpha")?])?;
    let after = ManagedRootsFile::serialize(&[managed_root("alpha")?, managed_root("aardvark")?])?;

    let config_before = load_files(Some(ZETA_THEN_DOCS), Some(&before))?;
    let sequence_before = names(&config_before);
    assert_eq!(sequence_before, ["zeta", "docs", "alpha"]);

    let config = load_files(Some(ZETA_THEN_DOCS), Some(&after))?;
    let sequence = names(&config);
    assert_eq!(sequence, ["zeta", "docs", "alpha", "aardvark"]);
    // The full ranked sequence of the roots that were already there is unchanged: the rule covers every pair of
    // survivors, not just the newcomer's position.
    let survivors: Vec<_> = sequence
        .iter()
        .filter(|name| sequence_before.contains(name))
        .copied()
        .collect();
    assert_eq!(survivors, sequence_before);
    // Every hand-declared root still outranks every managed one, which makes operator-then-managed the rule
    // rather than an accident of this fixture.
    for hand in ["zeta", "docs"] {
        for managed in ["alpha", "aardvark"] {
            assert!(
                rank(&config, hand)? < rank(&config, managed)?,
                "{hand} < {managed}"
            );
        }
    }
    Ok(())
}

#[test]
fn c2_removing_a_root_preserves_the_survivors_relative_order() -> TestResult {
    let all = [
        managed_root("alpha")?,
        managed_root("beta")?,
        managed_root("gamma")?,
    ];
    let without_beta: Vec<_> = all
        .into_iter()
        .filter(|root| root.name.value() != "beta")
        .collect();
    let config = load_files(
        Some(ZETA_THEN_DOCS),
        Some(&ManagedRootsFile::serialize(&without_beta)?),
    )?;
    assert_eq!(names(&config), ["zeta", "docs", "alpha", "gamma"]);
    Ok(())
}

#[test]
fn a_roots_conf_only_topology_ranks_the_synthesized_main_first_by_arithmetic_not_by_policy()
-> TestResult {
    // With no operator roots table, the synthesized docs is the only operator-side entry, so it ranks first because
    // it is the only thing there: the legacy behavior, and the only order that list could have.
    let config = load_files(None, Some("[roots.notes]\npath = \"/roots/n\"\n"))?;
    assert_eq!(names(&config), ["docs", "notes"]);
    assert_eq!(rank(&config, "docs")?, 0);
    Ok(())
}
