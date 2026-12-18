//! Configuration decoding validates theme stylesheet selections and direct-commit globs.

use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_config::{
    ConfigBootInspector, ConfigLoadError, ConfigLoader, ConfigValuePolicy, DecoderInputError,
    PlainbaseConfig, ThemeKeyRejection, ThemeRejectionReason, TomlParseError,
};
use plainbase_domain::content::TreePath;
use plainbase_domain::root::RootName;
use plainbase_domain::service::CommitGlob;
use plainbase_domain::theming::{ThemeLeaf, ThemeName, ThemeSelection};
use plainbase_fs::{FOLDER_META_NAME, Marker};
use tempfile::TempDir;

/// A disposable DATA_DIR, selected through the environment, holding the configuration files a test writes.
struct DataDir {
    temp: TempDir,
}

impl DataDir {
    fn new(operator: Option<&str>) -> Self {
        let data = Self {
            temp: tempfile::tempdir().unwrap(),
        };
        if let Some(text) = operator {
            data.write("plainbase.toml", text);
        }
        data
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path().join(name), text).unwrap();
    }

    fn path(&self) -> &Path {
        self.temp.path()
    }

    fn operator(&self) -> PathBuf {
        self.path().join("plainbase.toml")
    }

    fn load(&self) -> Result<PlainbaseConfig, ConfigLoadError> {
        self.load_with(&[])
    }

    fn load_with(&self, env: &[(&str, &str)]) -> Result<PlainbaseConfig, ConfigLoadError> {
        let mut env: IndexMap<String, String> = env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        env.insert(
            "DATA_DIR".to_owned(),
            self.path().to_str().unwrap().to_owned(),
        );
        // An explicit DATA_DIR skips the legacy directory probe, so the state directory also serves as the probe
        // and invocation directories.
        ConfigLoader::from_env_and_file(&env, self.path(), self.path())
    }

    /// Loads through the command funnel, returning its result and the error lines it printed.
    fn load_for_command(&self) -> (Option<PlainbaseConfig>, Vec<String>) {
        let mut errors = Vec::new();
        let config =
            ConfigLoader::load_for_command("serve", |line| errors.push(line), || self.load())
                .unwrap();
        (config, errors)
    }
}

fn load_theme(operator: Option<&str>) -> PlainbaseConfig {
    DataDir::new(operator).load().unwrap()
}

fn assert_theme(
    case: &str,
    actual: &PlainbaseConfig,
    selection: &ThemeSelection,
    rejections: &[ThemeKeyRejection],
    warnings: &[String],
) {
    assert_eq!(&actual.theme.selection, selection, "{case}");
    assert_eq!(actual.theme.rejections, rejections, "{case}");
    assert_eq!(
        ConfigValuePolicy::theme_warnings(actual),
        warnings,
        "{case}"
    );
}

/// A TOML syntax error names the file, line and column without quoting the offending content.
fn assert_syntax_error(operator: &str, line: usize, column: usize) {
    let data = DataDir::new(Some(operator));
    let Err(error) = data.load() else {
        panic!("{operator}: expected a TOML syntax error");
    };
    let ConfigLoadError::Toml(TomlParseError::Syntax { path, position }) = &error else {
        panic!("{operator}: expected a TOML syntax error, got {error:?}");
    };
    assert_eq!(path, &data.operator(), "{operator}");
    assert_eq!(
        (position.line, position.column),
        (line, column),
        "{operator}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "{}:{line}:{column}: invalid TOML",
            data.operator().to_str().unwrap()
        ),
        "{operator}"
    );
}

fn leaf(raw: &str) -> ThemeLeaf {
    ThemeLeaf::of(raw).unwrap()
}

fn selection(light: Option<&str>, dark: Option<&str>) -> ThemeSelection {
    ThemeSelection {
        light: light.map(leaf),
        dark: dark.map(leaf),
    }
}

/// Quotes `raw` as a TOML basic string, escaping backslashes, double quotes and newlines.
fn toml_string(raw: &str) -> String {
    format!(
        "\"{}\"",
        raw.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

fn light_rejection(reason: ThemeRejectionReason) -> ThemeKeyRejection {
    ThemeKeyRejection {
        key: "theme.light".to_owned(),
        reason,
        value_type: None,
    }
}

const INVALID_LEAF: &str = concat!(
    "is not a DATA_DIR theme name: optionally themes/, then 1 to 64 ASCII letters, digits, '_' or '-' ",
    "starting with a letter or digit, then .css, .yaml or .yml"
);

const BLOCK: &str = "[theme]\nlight = \"paper.css\"\ndark = \"night.css\"\n";
const INLINE: &str = r#"theme = { light = "paper.css", dark = "night.css" }"#;

#[test]
fn block_form_selects_both_definitions() {
    let selected = selection(Some("paper.css"), Some("night.css"));
    for operator in [BLOCK, INLINE] {
        assert_theme(operator, &load_theme(Some(operator)), &selected, &[], &[]);
    }
}

#[test]
fn dotted_form_equals_block_form() {
    let dotted = load_theme(Some(
        "theme.light = \"paper.css\"\ntheme.dark = \"night.css\"\n",
    ));
    assert_theme(
        "dotted",
        &dotted,
        &selection(Some("paper.css"), Some("night.css")),
        &[],
        &[],
    );
    for operator in [BLOCK, INLINE] {
        assert_eq!(dotted.theme, load_theme(Some(operator)).theme, "{operator}");
    }
}

#[test]
fn light_alone_leaves_dark_bundled() {
    assert_theme(
        "light",
        &load_theme(Some(r#"theme.light = "paper.css""#)),
        &selection(Some("paper.css"), None),
        &[],
        &[],
    );
}

#[test]
fn dark_alone_leaves_light_bundled() {
    assert_theme(
        "dark",
        &load_theme(Some(r#"theme.dark = "night.css""#)),
        &selection(None, Some("night.css")),
        &[],
        &[],
    );
}

#[test]
fn an_unquoted_stylesheet_name_is_a_toml_syntax_error() {
    // An unquoted stylesheet name is a TOML syntax error for the entire file.
    assert_syntax_error("theme.light = paper.css", 1, 15);
}

#[test]
fn both_modes_can_select_the_same_leaf() {
    assert_theme(
        "same",
        &load_theme(Some(
            r#"theme = { light = "paper.css", dark = "paper.css" }"#,
        )),
        &selection(Some("paper.css"), Some("paper.css")),
        &[],
        &[],
    );
}

#[test]
fn an_absent_theme_is_silently_bundled() {
    assert_theme(
        "absent",
        &load_theme(None),
        &ThemeSelection::BUNDLED,
        &[],
        &[],
    );
}

#[test]
fn an_empty_theme_block_is_silently_bundled() {
    for operator in ["[theme]\n", "theme = {}"] {
        assert_theme(
            operator,
            &load_theme(Some(operator)),
            &ThemeSelection::BUNDLED,
            &[],
            &[],
        );
    }
}

#[test]
fn an_unknown_theme_sibling_is_silently_ignored() {
    assert_theme(
        "extra",
        &load_theme(Some("theme.extra = 1")),
        &ThemeSelection::BUNDLED,
        &[],
        &[],
    );
}

#[test]
fn a_null_stylesheet_value_is_a_toml_syntax_error() {
    // TOML has no null value, so the entire file is refused.
    for mode in ["light", "dark"] {
        let operator = format!("theme.{mode} = null");
        assert_syntax_error(&operator, 1, operator.len() - "null".len() + 1);
    }
}

#[test]
fn type_light_is_rejected_without_string_coercion() {
    // The type diagnostic names an integer INTEGER. Quoted members keep the list and table valid TOML.
    for (value_type, value) in [
        ("INTEGER", "5"),
        ("BOOLEAN", "true"),
        ("LIST", "['paper.css']"),
        ("OBJECT", "{ value = 'paper.css' }"),
    ] {
        assert_theme(
            value_type,
            &load_theme(Some(&format!("theme.light = {value}"))),
            &ThemeSelection::BUNDLED,
            &[ThemeKeyRejection {
                key: "theme.light".to_owned(),
                reason: ThemeRejectionReason::NotAString,
                value_type: Some(value_type.to_owned()),
            }],
            &[format!(
                "theme.light is not a string (found {value_type}); serving the bundled light theme"
            )],
        );
    }
}

#[test]
fn label_light_is_rejected_as_blank() {
    for (label, raw) in [("empty", ""), ("spaces", "  ")] {
        assert_theme(
            label,
            &load_theme(Some(&format!("theme.light = \"{raw}\""))),
            &ThemeSelection::BUNDLED,
            &[ThemeKeyRejection {
                key: "theme.light".to_owned(),
                reason: ThemeRejectionReason::Blank,
                value_type: None,
            }],
            &["theme.light is blank; serving the bundled light theme".to_owned()],
        );
    }
}

#[test]
fn label_light_is_rejected_as_an_invalid_leaf() {
    let long_stem = format!("{}.css", "a".repeat(65));
    for (label, raw) in [
        ("65 character stem", long_stem.as_str()),
        ("missing stem", ".css"),
        ("leading hyphen", "-a.css"),
        ("leading underscore", "_a.css"),
        ("uppercase extension", "paper.CSS"),
        ("extra dot", "paper.min.css"),
        ("missing extension", "paper"),
        ("extra extension", "paper.css.bak"),
        ("parent traversal", "../paper.css"),
        ("forward slash", "a/b.css"),
        ("backslash", "a\\b.css"),
        ("URL", "https://x/a.css"),
        ("percent encoding", "p%61per.css"),
        ("leading space", " paper.css"),
        ("trailing newline", "paper.css\n"),
        ("accented letter", "päper.css"),
        ("full width digits", "１２.css"),
    ] {
        assert_theme(
            label,
            &load_theme(Some(&format!("theme.light = {}", toml_string(raw)))),
            &ThemeSelection::BUNDLED,
            &[light_rejection(ThemeRejectionReason::NotALeaf)],
            &[format!(
                "theme.light {INVALID_LEAF}; serving the bundled light theme"
            )],
        );
    }
}

#[test]
fn invalid_dark_is_rejected_without_affecting_the_other_mode() {
    assert_theme(
        "dark",
        &load_theme(Some(r#"theme.dark = "../paper.css""#)),
        &ThemeSelection::BUNDLED,
        &[ThemeKeyRejection {
            key: "theme.dark".to_owned(),
            reason: ThemeRejectionReason::NotALeaf,
            value_type: None,
        }],
        &[format!(
            "theme.dark {INVALID_LEAF}; serving the bundled dark theme"
        )],
    );
}

#[test]
fn override_alias_raw_is_rejected_before_the_grammar_check() {
    for raw in [
        "custom.css",
        "Custom.css",
        "CUSTOM.css",
        "cUsToM.css",
        "CUSTOM.CSS",
        "themes/custom.css",
        "themes/Custom.css",
        "THEMES/CUSTOM.CSS",
    ] {
        assert_theme(
            raw,
            &load_theme(Some(&format!("theme.light = {}", toml_string(raw)))),
            &ThemeSelection::BUNDLED,
            &[light_rejection(ThemeRejectionReason::OverrideName)],
            &[concat!(
                "theme.light uses a name reserved for the fixed DATA_DIR/custom.css override and cannot be selected; ",
                "serving the bundled light theme"
            )
            .to_owned()],
        );
    }
}

#[test]
fn data_dir_owned_names_cannot_select_a_theme_at_either_allowed_location() {
    let config = load_theme(None);
    let databases = [
        config.app_database_path(),
        config.search_database_path(),
        config.discussion_database_path(),
    ];
    let mut owned = vec![
        PlainbaseConfig::MANAGED_ROOTS_FILE,
        Marker::DataDir.file_name(),
        Marker::Roots.file_name(),
        FOLDER_META_NAME,
    ];
    owned.extend(
        databases
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap()),
    );
    owned.extend([
        "plainbase.conf",
        "mirror",
        "mirror-state",
        "git-home",
        "tmp",
        "restore-pending",
    ]);
    // The TOML operator file and the legacy managed roots file are DATA_DIR-owned names too.
    owned.extend(["plainbase.toml", PlainbaseConfig::LEGACY_MANAGED_ROOTS_FILE]);
    for name in owned {
        assert_eq!(ThemeLeaf::of(name), None, "{name}");
        assert_eq!(
            ThemeLeaf::of(&format!("themes/{name}")),
            None,
            "themes/{name}"
        );
    }
}

#[test]
fn a_null_theme_parent_is_a_toml_syntax_error() {
    // TOML has no null value, so the entire file is refused.
    assert_syntax_error("theme = null", 1, 9);
}

#[test]
fn a_string_parent_rejects_the_block_once() {
    assert_theme(
        "string",
        &load_theme(Some(r#"theme = "paper.css""#)),
        &ThemeSelection::BUNDLED,
        &[ThemeKeyRejection {
            key: "theme".to_owned(),
            reason: ThemeRejectionReason::NotABlock,
            value_type: Some("STRING".to_owned()),
        }],
        &[concat!(
            r#"theme must be a block such as [theme] with light = "<name>.css" (found STRING); "#,
            "serving the bundled light and dark themes"
        )
        .to_owned()],
    );
}

#[test]
fn an_invalid_light_preserves_a_selected_dark() {
    assert_theme(
        "light",
        &load_theme(Some(
            r#"theme = { light = "../paper.css", dark = "paper.css" }"#,
        )),
        &selection(None, Some("paper.css")),
        &[light_rejection(ThemeRejectionReason::NotALeaf)],
        &[format!(
            "theme.light {INVALID_LEAF}; serving the bundled light theme"
        )],
    );
}

#[test]
fn environment_aliases_never_select_a_definition() {
    let config = DataDir::new(None)
        .load_with(&[
            ("THEME_LIGHT", "paper.css"),
            ("PLAINBASE_THEME_LIGHT", "paper.css"),
        ])
        .unwrap();
    assert_theme("environment", &config, &ThemeSelection::BUNDLED, &[], &[]);
}

#[test]
fn managed_roots_cannot_select_a_definition() {
    let data = DataDir::new(None);
    // A key after a [roots] header would belong to roots, so the empty table is written inline first.
    data.write(
        PlainbaseConfig::MANAGED_ROOTS_FILE,
        "roots = {}\ntheme.light = \"paper.css\"\n",
    );
    assert_theme(
        "managed",
        &data.load().unwrap(),
        &ThemeSelection::BUNDLED,
        &[],
        &[],
    );
    // Broken syntax at the same path refuses the start, so the file above was read.
    data.write(PlainbaseConfig::MANAGED_ROOTS_FILE, "roots = ");
    assert!(data.load().is_err());
}

#[test]
fn managed_roots_cannot_name_or_assign_a_theme() {
    // The operator file has a [theme] table, so the decoder reaches its named and roots reads.
    let data = DataDir::new(Some(PAPER));
    data.write(
        PlainbaseConfig::MANAGED_ROOTS_FILE,
        "roots = {}\n[theme.named.ink]\nlight = \"ink.css\"\n[theme.roots]\ndocs = \"paper\"\n",
    );
    let config = data.load().unwrap();
    assert_named("managed", &config, &[paper()], &[], &[]);
    assert_theme("managed", &config, &ThemeSelection::BUNDLED, &[], &[]);
}

#[test]
fn a_rejected_label_is_absent_from_rejection_facts_and_warnings() {
    for (label, raw) in [
        ("absolute path", "/abs/zz-sentinel-a1.css"),
        ("relative path", "../zz-sentinel-b2.css"),
        ("URL", "https://zz-sentinel-c3/a.css"),
    ] {
        let config = load_theme(Some(&format!("theme.light = {}", toml_string(raw))));
        let warnings = ConfigValuePolicy::theme_warnings(&config);
        assert_eq!(config.theme.rejections.len(), 1, "{label}");
        assert_eq!(warnings.len(), 1, "{label}");
        assert!(
            !format!("{:?}", config.theme.rejections).contains("zz-sentinel"),
            "{label}"
        );
        assert!(
            warnings
                .iter()
                .all(|warning| !warning.contains("zz-sentinel")),
            "{label}"
        );
    }
}

#[test]
fn the_command_funnel_accepts_rejected_theme_values_without_an_error_line() {
    let (config, errors) =
        DataDir::new(Some(r#"theme = { light = "../paper.css", dark = 5 }"#)).load_for_command();
    assert!(config.is_some());
    assert_eq!(errors, Vec::<String>::new());
}

#[test]
fn the_command_funnel_still_refuses_whole_file_syntax_errors() {
    let (config, errors) = DataDir::new(Some("theme { light = ")).load_for_command();
    assert!(config.is_none());
    assert_eq!(errors.len(), 1);
    assert!(errors.iter().all(|line| line.starts_with("serve:")));
}

fn name(raw: &str) -> ThemeName {
    ThemeName::of(raw).unwrap()
}

fn rejection(
    key: &str,
    reason: ThemeRejectionReason,
    value_type: Option<&str>,
) -> ThemeKeyRejection {
    ThemeKeyRejection {
        key: key.to_owned(),
        reason,
        value_type: value_type.map(str::to_owned),
    }
}

/// Checks the named pairs and root assignments, which `assert_theme` does not look at, and the rejections.
fn assert_named(
    case: &str,
    actual: &PlainbaseConfig,
    named: &[(&str, ThemeSelection)],
    roots: &[(&str, &str)],
    rejections: &[ThemeKeyRejection],
) {
    let named: Vec<_> = named
        .iter()
        .map(|(raw, selection)| (name(raw), selection.clone()))
        .collect();
    let roots: Vec<_> = roots
        .iter()
        .map(|(root, theme)| (RootName::require(root).unwrap(), name(theme)))
        .collect();
    assert_eq!(actual.theme.named, named, "{case}");
    assert_eq!(actual.theme.roots, roots, "{case}");
    assert_eq!(actual.theme.rejections, rejections, "{case}");
}

const PAPER: &str =
    "[theme.named.paper]\nlight = \"paper-light.css\"\ndark = \"themes/paper-dark.yaml\"\n";

fn paper() -> (&'static str, ThemeSelection) {
    (
        "paper",
        selection(Some("paper-light.css"), Some("themes/paper-dark.yaml")),
    )
}

/// `alpha` and `zeta` pairs declared around `entry`.
fn between_neighbours(entry: &str) -> String {
    format!(
        "[theme.named.alpha]\nlight = \"alpha.css\"\n{entry}\n[theme.named.zeta]\nlight = \"zeta.css\"\n"
    )
}

fn neighbours() -> [(&'static str, ThemeSelection); 2] {
    [
        ("alpha", selection(Some("alpha.css"), None)),
        ("zeta", selection(Some("zeta.css"), None)),
    ]
}

#[test]
fn a_named_pair_selects_both_definitions() {
    assert_named("pair", &load_theme(Some(PAPER)), &[paper()], &[], &[]);
}

#[test]
fn named_pairs_keep_their_config_order() {
    assert_named(
        "order",
        &load_theme(Some(
            "[theme.named.zeta]\nlight = \"zeta.css\"\n[theme.named.alpha]\nlight = \"alpha.css\"\n",
        )),
        &[
            ("zeta", selection(Some("zeta.css"), None)),
            ("alpha", selection(Some("alpha.css"), None)),
        ],
        &[],
        &[],
    );
}

#[test]
fn a_one_sided_pair_leaves_the_other_side_bundled() {
    // The missing side is bundled, not taken from the install default.
    let config = load_theme(Some(
        "[theme]\nlight = \"house.css\"\n[theme.named.paper]\ndark = \"night.css\"\n",
    ));
    assert_eq!(config.theme.selection, selection(Some("house.css"), None));
    assert_named(
        "dark only",
        &config,
        &[("paper", selection(None, Some("night.css")))],
        &[],
        &[],
    );
}

#[test]
fn a_pair_with_no_valid_side_is_listed_and_assignable() {
    assert_named(
        "empty pair",
        &load_theme(Some(
            "[theme.named.paper]\n[theme.roots]\ndocs = \"paper\"\n",
        )),
        &[("paper", ThemeSelection::BUNDLED)],
        &[("docs", "paper")],
        &[],
    );
}

#[test]
fn a_named_key_that_is_not_a_theme_name_is_rejected_and_its_neighbours_survive() {
    assert_named(
        "uppercase",
        &load_theme(Some(&between_neighbours(
            "[theme.named.Paper]\nlight = \"paper.css\"",
        ))),
        &neighbours(),
        &[],
        &[rejection(
            "theme.named",
            ThemeRejectionReason::NotAName,
            None,
        )],
    );
}

#[test]
fn each_reserved_name_is_rejected_and_its_neighbours_survive() {
    for reserved in ["default", "light", "dark"] {
        assert_named(
            reserved,
            &load_theme(Some(&between_neighbours(&format!(
                "[theme.named.{reserved}]\nlight = \"paper.css\""
            )))),
            &neighbours(),
            &[],
            &[rejection(
                &format!("theme.named.{reserved}"),
                ThemeRejectionReason::NotAName,
                None,
            )],
        );
    }
}

#[test]
fn a_non_table_theme_named_is_not_a_block() {
    assert_named(
        "string",
        &load_theme(Some("theme.named = \"paper\"")),
        &[],
        &[],
        &[rejection(
            "theme.named",
            ThemeRejectionReason::NotABlock,
            Some("STRING"),
        )],
    );
}

#[test]
fn a_pair_given_as_a_plain_value_is_not_a_block_and_not_listed() {
    assert_named(
        "plain value",
        &load_theme(Some("theme.named.paper = \"paper.css\"")),
        &[],
        &[],
        &[rejection(
            "theme.named.paper",
            ThemeRejectionReason::NotABlock,
            Some("STRING"),
        )],
    );
}

#[test]
fn a_bad_leaf_in_a_pair_is_rejected_and_keeps_the_other_side() {
    assert_named(
        "light",
        &load_theme(Some(
            "[theme.named.paper]\nlight = \"../paper.css\"\ndark = \"night.css\"\n",
        )),
        &[("paper", selection(None, Some("night.css")))],
        &[],
        &[rejection(
            "theme.named.paper.light",
            ThemeRejectionReason::NotALeaf,
            None,
        )],
    );
}

#[test]
fn theme_roots_assigns_a_pair_to_a_root_from_the_managed_roots_file() {
    let data = DataDir::new(Some(&format!(
        "{PAPER}[theme.roots]\nhandbook = \"paper\"\n"
    )));
    data.write(
        PlainbaseConfig::MANAGED_ROOTS_FILE,
        "[roots.handbook]\npath = \"/roots/handbook\"\n",
    );
    assert_named(
        "managed root",
        &data.load().unwrap(),
        &[paper()],
        &[("handbook", "paper")],
        &[],
    );
}

#[test]
fn a_root_theme_naming_no_listed_pair_is_rejected() {
    assert_named(
        "unknown theme",
        &load_theme(Some(&format!("{PAPER}[theme.roots]\ndocs = \"nosuch\"\n"))),
        &[paper()],
        &[],
        &[rejection(
            "theme.roots.docs",
            ThemeRejectionReason::UnknownTheme,
            None,
        )],
    );
}

#[test]
fn a_root_theme_may_name_a_shipped_pair() {
    assert_named(
        "shipped",
        &load_theme(Some("[theme.roots]\ndocs = \"sepia\"\n")),
        &[],
        &[("docs", "sepia")],
        &[],
    );
}

#[test]
fn a_root_theme_may_name_the_bundled_pair() {
    assert_named(
        "bundled",
        &load_theme(Some("[theme.roots]\ndocs = \"plainbase\"\n")),
        &[],
        &[("docs", "plainbase")],
        &[],
    );
}

#[test]
fn a_root_theme_naming_a_declared_pair_with_a_shipped_name_assigns_the_declared_pair() {
    assert_named(
        "declared",
        &load_theme(Some(
            "[theme.named.sepia]\nlight = \"mine.css\"\n[theme.roots]\ndocs = \"sepia\"\n",
        )),
        &[("sepia", selection(Some("mine.css"), None))],
        &[("docs", "sepia")],
        &[],
    );
}

#[test]
fn a_root_theme_for_an_unconfigured_root_is_rejected() {
    assert_named(
        "unknown root",
        &load_theme(Some(&format!("{PAPER}[theme.roots]\nnosuch = \"paper\"\n"))),
        &[paper()],
        &[],
        &[rejection(
            "theme.roots.nosuch",
            ThemeRejectionReason::UnknownRoot,
            None,
        )],
    );
}

#[test]
fn a_non_string_root_theme_is_rejected() {
    assert_named(
        "integer",
        &load_theme(Some(&format!("{PAPER}[theme.roots]\ndocs = 5\n"))),
        &[paper()],
        &[],
        &[rejection(
            "theme.roots.docs",
            ThemeRejectionReason::NotAString,
            Some("INTEGER"),
        )],
    );
}

#[test]
fn a_non_table_theme_roots_is_not_a_block_and_keeps_the_pairs() {
    assert_named(
        "string",
        &load_theme(Some(&format!("[theme]\nroots = \"paper\"\n{PAPER}"))),
        &[paper()],
        &[],
        &[rejection(
            "theme.roots",
            ThemeRejectionReason::NotABlock,
            Some("STRING"),
        )],
    );
}

/// The one rejection and one warning for `operator`, neither of which may contain `zz-sentinel`.
fn assert_unechoed(operator: &str, expected: ThemeKeyRejection) {
    let config = load_theme(Some(operator));
    let warnings = ConfigValuePolicy::theme_warnings(&config);
    assert_eq!(config.theme.rejections, [expected]);
    assert!(!format!("{:?}", config.theme.rejections).contains("zz-sentinel"));
    assert_eq!(warnings.len(), 1);
    assert!(!warnings[0].contains("zz-sentinel"), "{}", warnings[0]);
}

#[test]
fn a_quoted_theme_named_key_holding_a_path_is_not_echoed() {
    assert_unechoed(
        "[theme.named.\"../zz-sentinel/a.css\"]\nlight = \"a.css\"\n",
        rejection("theme.named", ThemeRejectionReason::NotAName, None),
    );
}

#[test]
fn a_quoted_theme_roots_key_holding_a_path_is_not_echoed() {
    assert_unechoed(
        &format!("{PAPER}[theme.roots]\n\"/zz-sentinel/root\" = \"paper\"\n"),
        rejection("theme.roots", ThemeRejectionReason::UnknownRoot, None),
    );
}

fn assert_warnings(operator: &str, expected: &[String]) {
    assert_eq!(
        ConfigValuePolicy::theme_warnings(&load_theme(Some(operator))),
        expected,
        "{operator}"
    );
}

const NOT_A_NAME: &str = concat!(
    "key is not a theme name: a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)* of 2 to 32 characters, ",
    "other than default, light and dark; ignoring it"
);

#[test]
fn theme_named_warnings_name_the_table_alone() {
    assert_warnings(
        "theme.named = 5",
        &["theme.named must be a table (found INTEGER); ignoring it".to_owned()],
    );
    assert_warnings(
        "[theme.named.Paper]\nlight = \"paper.css\"\n",
        &[format!("theme.named {NOT_A_NAME}")],
    );
}

#[test]
fn named_pair_warnings_name_the_pair() {
    assert_warnings(
        "theme.named.paper = \"paper.css\"",
        &["theme.named.paper must be a table (found STRING); ignoring it".to_owned()],
    );
    assert_warnings(
        "[theme.named.default]\n",
        &[format!("theme.named.default {NOT_A_NAME}")],
    );
}

#[test]
fn a_named_light_side_warning_serves_the_bundled_light_theme() {
    assert_warnings(
        "[theme.named.paper]\nlight = \"../paper.css\"\n",
        &[format!(
            "theme.named.paper.light {INVALID_LEAF}; serving the bundled light theme"
        )],
    );
}

#[test]
fn a_named_dark_side_warning_serves_the_bundled_dark_theme() {
    assert_warnings(
        "[theme.named.paper]\ndark = \"../paper.css\"\n",
        &[format!(
            "theme.named.paper.dark {INVALID_LEAF}; serving the bundled dark theme"
        )],
    );
}

#[test]
fn theme_roots_warnings_name_the_table_alone() {
    assert_warnings(
        "theme.roots = 5",
        &["theme.roots must be a table (found INTEGER); ignoring it".to_owned()],
    );
    assert_warnings(
        "[theme.roots]\nBad = \"paper\"\n",
        &["theme.roots key is not a configured root; ignoring it".to_owned()],
    );
}

#[test]
fn root_assignment_warnings_name_the_root() {
    assert_warnings(
        "[theme.roots]\nnosuch = \"paper\"\n",
        &["theme.roots.nosuch key is not a configured root; ignoring it".to_owned()],
    );
    assert_warnings(
        "[theme.roots]\ndocs = \"nosuch\"\n",
        &["theme.roots.docs names no theme listed under theme.named; ignoring it".to_owned()],
    );
    assert_warnings(
        "[theme.roots]\ndocs = 5\n",
        &["theme.roots.docs is not a string (found INTEGER); ignoring it".to_owned()],
    );
}

// A glob inside the direct-commit policy lets an agent's write land unreviewed, so no configuration that authorizes
// something today may authorize anything different after an upgrade. That is why per-root globs are a table keyed by
// root rather than a `<root>:<pattern>` prefix: a colon is legal in both paths and globs, so an in-string grammar
// would move an existing pattern into a new root the day a root of that name was added.

const TWO_ROOTS: &str =
    r#"roots = { docs = { path = "/roots/m" }, archive = { path = "/roots/a" } }"#;

fn path(raw: &str) -> TreePath {
    TreePath::require(raw).unwrap()
}

fn archive() -> RootName {
    RootName::require("archive").unwrap()
}

fn commit_globs(operator: &str, env: &[(&str, &str)]) -> Vec<CommitGlob> {
    let config = DataDir::new(Some(operator)).load_with(env).unwrap();
    ConfigValuePolicy::agent_direct_commit_globs(&config).unwrap()
}

/// The single glob declared for `root`.
fn root_glob<'a>(globs: &'a [CommitGlob], root: &RootName) -> &'a CommitGlob {
    let mut declared = globs.iter().filter(|glob| glob.root() == root);
    let glob = declared.next().unwrap();
    assert!(declared.next().is_none(), "more than one glob for {root:?}");
    glob
}

fn load_refusal(operator: &str, env: &[(&str, &str)]) -> DecoderInputError {
    match DataDir::new(Some(operator)).load_with(env) {
        Err(ConfigLoadError::Decode(error)) => error,
        Err(error) => panic!("expected a decoding refusal, got {error:?}"),
        Ok(_) => panic!("expected a decoding refusal"),
    }
}

/// The single roots warning about direct-commit globs.
fn glob_warning(operator: &str) -> String {
    let config = DataDir::new(Some(operator)).load().unwrap();
    let mut warnings = ConfigBootInspector::roots_warnings(&config)
        .unwrap()
        .into_iter()
        .filter(|warning| warning.contains("agentDirectCommit"));
    let warning = warnings.next().unwrap();
    assert!(warnings.next().is_none());
    warning
}

#[test]
fn the_retarget_pin_a_colon_bearing_main_glob_stays_a_main_glob_even_once_a_root_of_that_name_exists()
 {
    let globs = commit_globs(
        &format!("{TWO_ROOTS}\nauth.agentDirectCommit.globs = [\"archive:2024/**\"]\n"),
        &[],
    );
    // The pattern did not move: it still authorizes the colon-bearing folder in the primary root.
    assert_eq!(globs.len(), 1);
    assert_eq!(globs[0].root(), &RootName::PRIMARY);
    assert!(globs[0].matches(&path("archive:2024/plan.md")));
    // And it grants nothing inside the archive root, the escalation an in-string grammar would have created.
    assert!(globs.iter().all(|glob| glob.root() != &archive()));
    assert!(
        globs
            .iter()
            .all(|glob| !glob.matches(&path("2024/plan.md")))
    );
}

#[test]
fn a_globs_list_without_a_per_root_block_roots_every_entry_at_the_primary() {
    let globs = commit_globs(
        &format!("{TWO_ROOTS}\nauth.agentDirectCommit.globs = [\"notes/**\", \"guides/*.md\"]\n"),
        &[],
    );
    assert_eq!(
        globs.iter().map(CommitGlob::root).collect::<Vec<_>>(),
        [&RootName::PRIMARY, &RootName::PRIMARY]
    );
    assert!(globs[0].matches(&path("notes/a.md")));
    assert!(globs[1].matches(&path("guides/a.md")));
}

#[test]
fn the_per_root_block_is_the_only_way_to_grant_an_extra_root_and_it_is_opt_in() {
    let globs = commit_globs(
        &format!(
            "{TWO_ROOTS}\nauth.agentDirectCommit.globs = [\"notes/**\"]\nauth.agentDirectCommit.roots.archive = [\"2024/**\"]\n"
        ),
        &[],
    );
    assert!(root_glob(&globs, &RootName::PRIMARY).matches(&path("notes/a.md")));
    assert!(root_glob(&globs, &archive()).matches(&path("2024/plan.md")));
}

#[test]
fn roots_docs_alone_is_a_complete_primary_grant_source_rather_than_an_empty_legacy_fallback() {
    let globs = commit_globs(
        &format!(
            "{TWO_ROOTS}\nauth.agentDirectCommit.roots = {{ docs = [\"drafts/**\"], archive = [\"2024/**\"] }}\n"
        ),
        &[],
    );
    assert!(root_glob(&globs, &RootName::PRIMARY).matches(&path("drafts/plan.md")));
    assert!(root_glob(&globs, &archive()).matches(&path("2024/plan.md")));
}

#[test]
fn the_env_var_still_overrides_the_primary_roots_file_list_and_leaves_an_extras_only_block_intact_the_legal_combination()
 {
    let globs = commit_globs(
        &format!(
            "{TWO_ROOTS}\nauth.agentDirectCommit.globs = [\"notes/**\"]\nauth.agentDirectCommit.roots.archive = [\"2024/**\"]\n"
        ),
        &[("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", "from-env/**")],
    );
    // The environment wins over the file key, as it always has.
    assert!(root_glob(&globs, &RootName::PRIMARY).matches(&path("from-env/a.md")));
    // Per-root globs come only from the file, since no environment variable spells a roots table, so they survive.
    assert!(root_glob(&globs, &archive()).matches(&path("2024/plan.md")));
}

#[test]
fn globs_roots_docs_together_refuse_at_boot_naming_both_keys_never_a_union_never_a_silent_winner() {
    let error = load_refusal(
        &format!(
            "{TWO_ROOTS}\nauth.agentDirectCommit.globs = [\"notes/**\"]\nauth.agentDirectCommit.roots.docs = [\"other/**\"]\n"
        ),
        &[],
    );
    assert!(matches!(error, DecoderInputError::PrimaryGlobFileConflict));
    let message = error.to_string();
    assert!(message.contains("agentDirectCommit.globs"));
    assert!(message.contains("agentDirectCommit.roots.docs"));
}

#[test]
fn the_env_var_roots_docs_together_also_refuse_the_env_var_is_a_third_spelling_of_the_same_one_key()
{
    // Together with the next test this shows the refusal is about the conflict, not the variable: a union would widen
    // what an agent may commit unreviewed, and a winner would drop an authorization the operator wrote.
    let error = load_refusal(
        &format!("{TWO_ROOTS}\nauth.agentDirectCommit.roots.docs = [\"other/**\"]\n"),
        &[("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", "from-env/**")],
    );
    assert!(matches!(
        error,
        DecoderInputError::PrimaryGlobEnvironmentConflict
    ));
    let message = error.to_string();
    assert!(message.contains("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS"));
    assert!(message.contains("agentDirectCommit.roots.docs"));
}

#[test]
fn the_same_config_without_roots_docs_loads_with_the_env_var_as_the_primary_roots_list_the_refusal_is_about_the_conflict()
 {
    let globs = commit_globs(
        &format!("{TWO_ROOTS}\nauth.agentDirectCommit.roots.archive = [\"2024/**\"]\n"),
        &[("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", "from-env/**")],
    );
    assert!(root_glob(&globs, &RootName::PRIMARY).matches(&path("from-env/a.md")));
}

#[test]
fn an_unknown_root_key_in_the_block_refuses_at_boot_naming_the_key() {
    let error = load_refusal(
        &format!("{TWO_ROOTS}\nauth.agentDirectCommit.roots.nosuchroot = [\"**\"]\n"),
        &[],
    );
    assert!(matches!(
        &error,
        DecoderInputError::UnconfiguredPolicyRoot { key, .. } if key == "nosuchroot"
    ));
    // A glob for a root that does not exist authorizes nothing, and an operator who wrote it believes it does.
    assert!(
        error
            .to_string()
            .contains("auth.agentDirectCommit.roots.nosuchroot")
    );
}

#[test]
fn an_illegal_slug_block_key_refuses_with_the_parseroot_message() {
    let error = load_refusal(
        &format!("{TWO_ROOTS}\nauth.agentDirectCommit.roots.\"Not A Root\" = [\"**\"]\n"),
        &[],
    );
    assert!(matches!(
        &error,
        DecoderInputError::InvalidPolicyRootName(key) if key == "Not A Root"
    ));
    assert!(error.to_string().contains("not a valid root name"));
}

#[test]
fn a_direct_commit_glob_on_a_non_editable_root_warns_the_editable_gate_denies_first_so_it_can_grant_nothing()
 {
    let warning = glob_warning(concat!(
        r#"roots = { docs = { path = "/roots/m" }, archive = { path = "/roots/a", editable = false } }"#,
        "\nauth.agentDirectCommit.roots.archive = [\"**\"]\n"
    ));
    // Silently doing nothing is how an operator ends up believing an agent has write access it does not have.
    assert!(warning.contains("archive"));
    assert!(warning.contains("editable = false"));
}

#[test]
fn the_same_warning_covers_a_non_editable_main_whose_globs_live_in_their_own_key_not_the_by_root_block()
 {
    let warning = glob_warning(concat!(
        r#"roots = { docs = { path = "/roots/m", editable = false }, archive = { path = "/roots/a" } }"#,
        "\nauth.agentDirectCommit.globs = [\"**\"]\n"
    ));
    // The primary root is the one every glob was written for, so a walk of the by-root table alone would miss the
    // likeliest trap of all.
    assert!(warning.contains("docs"));
    assert!(warning.contains("editable = false"));
}
