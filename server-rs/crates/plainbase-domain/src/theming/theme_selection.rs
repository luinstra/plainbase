//! Port of `server/src/main/kotlin/com/plainbase/domain/theming/ThemeSelection.kt`.

use std::fmt;

pub const THEMES_DIRECTORY: &str = "themes";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ThemeMode {
    Light,
    Dark,
}

impl ThemeMode {
    /// Kotlin `entries`, in declaration order.
    pub const ENTRIES: [ThemeMode; 2] = [ThemeMode::Light, ThemeMode::Dark];

    /// Kotlin `name`: the constant as declared.
    pub fn name(self) -> &'static str {
        match self {
            ThemeMode::Light => "LIGHT",
            ThemeMode::Dark => "DARK",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ThemeFormat {
    Css,
    TintedScheme,
}

impl ThemeFormat {
    /// Kotlin `name`: the constant as declared.
    pub fn name(self) -> &'static str {
        match self {
            ThemeFormat::Css => "CSS",
            ThemeFormat::TintedScheme => "TINTED_SCHEME",
        }
    }
}

/// A theme filename whose `.css`, `.yaml` or `.yml` suffix excludes every DATA_DIR-owned name.
/// [`THEMES_DIRECTORY`] is the only directory a selection can name, exactly one level deep.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThemeLeaf(String);

impl ThemeLeaf {
    pub fn value(&self) -> &str {
        &self.0
    }

    pub fn format(&self) -> ThemeFormat {
        if self.0.ends_with(".css") {
            ThemeFormat::Css
        } else {
            ThemeFormat::TintedScheme
        }
    }

    pub fn of(raw: &str) -> Option<ThemeLeaf> {
        (!Self::names_override(raw) && is_leaf(raw)).then(|| ThemeLeaf(raw.to_owned()))
    }

    pub fn names_override(raw: &str) -> bool {
        equals_ignore_case(raw, "custom.css")
            || equals_ignore_case(raw, &format!("{THEMES_DIRECTORY}/custom.css"))
    }
}

impl fmt::Display for ThemeLeaf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

// hazard 7: Java `LEAF.matches(raw)`, a whole-string match of
// `(themes/)?[A-Za-z0-9][A-Za-z0-9_-]{0,63}\.(css|yaml|yml)` compiled without flags. Every class is
// explicit ASCII. The stem class excludes `/` and `.`, so the optional group is the same as stripping
// the prefix, and the stem ends at the first `.` with no backtracking.
fn is_leaf(raw: &str) -> bool {
    let name = raw
        .strip_prefix(THEMES_DIRECTORY)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(raw);
    let Some((stem, extension)) = name.split_once('.') else {
        return false;
    };
    let mut chars = stem.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        // One leading character plus at most 63: the stem is ASCII here, so bytes count characters.
        && stem.len() <= 64
        && matches!(extension, "css" | "yaml" | "yml")
}

// hazard 4: provisional until D7. Kotlin `equals(ignoreCase = true)` is the JDK's `equalsIgnoreCase`,
// which compares equal-length UTF-16 strings unit by unit through `Character.toUpperCase` and
// `toLowerCase`. Against these all-lowercase ASCII targets the JDK 25 tables match each letter's ASCII
// case pair and nothing else, except U+017F (long s), which matches `s`. No supplementary character
// matches any target character, so comparing by `char` gives the same answer as by UTF-16 unit.
fn equals_ignore_case(raw: &str, target: &str) -> bool {
    raw.chars().count() == target.len()
        && raw
            .chars()
            .zip(target.chars())
            .all(|(c, t)| c.eq_ignore_ascii_case(&t) || (c == '\u{17F}' && t == 's'))
}

/// A null leaf uses the bundled definition for that mode.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThemeSelection {
    pub light: Option<ThemeLeaf>,
    pub dark: Option<ThemeLeaf>,
}

impl ThemeSelection {
    pub const BUNDLED: ThemeSelection = ThemeSelection {
        light: None,
        dark: None,
    };

    pub fn leaf(&self, mode: ThemeMode) -> Option<&ThemeLeaf> {
        match mode {
            ThemeMode::Light => self.light.as_ref(),
            ThemeMode::Dark => self.dark.as_ref(),
        }
    }
}

#[derive(Debug)]
pub struct ThemeBuiltins {
    pub light: Vec<u8>,
    pub dark: Vec<u8>,
}

impl ThemeBuiltins {
    pub fn definition(&self, mode: ThemeMode) -> &[u8] {
        match mode {
            ThemeMode::Light => &self.light,
            ThemeMode::Dark => &self.dark,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_label() {
        let accepted = [
            ("plain stem", "paper.css".to_owned()),
            ("single character stem", "a.css".to_owned()),
            ("64 character stem", "a".repeat(64) + ".css"),
            ("mixed case and separators", "Dracula_2-dark.css".to_owned()),
            ("uppercase stem", "PAPER.css".to_owned()),
            ("yaml scheme", "paper.yaml".to_owned()),
            ("yml scheme", "paper.yml".to_owned()),
            ("theme directory stylesheet", "themes/paper.css".to_owned()),
            ("theme directory scheme", "themes/dracula.yaml".to_owned()),
            (
                "theme directory 64 character stem",
                "themes/".to_owned() + &"a".repeat(64) + ".yaml",
            ),
            ("custom scheme", "custom.yaml".to_owned()),
        ];
        for (label, raw) in accepted {
            let leaf = ThemeLeaf::of(&raw).unwrap_or_else(|| panic!("accepts {label}"));
            assert_eq!(leaf.value(), raw, "accepts {label}");
        }
    }

    #[test]
    fn rejects_label() {
        let rejected = [
            ("65 character stem", "a".repeat(65) + ".css"),
            ("missing stem", ".css".to_owned()),
            ("leading hyphen", "-a.css".to_owned()),
            ("leading underscore", "_a.css".to_owned()),
            ("uppercase extension", "paper.CSS".to_owned()),
            ("uppercase override extension", "CUSTOM.CSS".to_owned()),
            ("extra dot", "paper.min.css".to_owned()),
            ("missing extension", "paper".to_owned()),
            ("extra extension", "paper.css.bak".to_owned()),
            ("parent traversal", "../paper.css".to_owned()),
            ("forward slash", "a/b.css".to_owned()),
            ("backslash", "a\\b.css".to_owned()),
            ("URL", "https://x/a.css".to_owned()),
            ("percent encoding", "p%61per.css".to_owned()),
            ("leading space", " paper.css".to_owned()),
            ("trailing newline", "paper.css\n".to_owned()),
            ("accented letter", "päper.css".to_owned()),
            ("full width digits", "１２.css".to_owned()),
            ("empty string", String::new()),
            (
                "theme directory parent traversal",
                "themes/../a.css".to_owned(),
            ),
            ("uppercase theme directory", "Themes/a.css".to_owned()),
            ("empty path segment", "themes//a.css".to_owned()),
            ("nested theme directory", "themes/sub/a.css".to_owned()),
            ("theme directory missing extension", "themes/x".to_owned()),
            ("different directory", "theme/a.css".to_owned()),
            ("absolute theme directory", "/themes/a.css".to_owned()),
            ("theme directory without filename", "themes/".to_owned()),
            ("uppercase scheme extension", "paper.YAML".to_owned()),
            ("scheme extra extension", "paper.yaml.bak".to_owned()),
            (
                "theme directory 65 character stem",
                "themes/".to_owned() + &"a".repeat(65) + ".css",
            ),
        ];
        for (label, raw) in rejected {
            assert_eq!(ThemeLeaf::of(&raw), None, "rejects {label}");
        }
    }

    const OVERRIDE_ALIASES: [&str; 8] = [
        "custom.css",
        "Custom.css",
        "CUSTOM.css",
        "cUsToM.css",
        "CUSTOM.CSS",
        "themes/custom.css",
        "themes/Custom.css",
        "THEMES/CUSTOM.CSS",
    ];

    #[test]
    fn rejects_override_alias_raw() {
        for raw in OVERRIDE_ALIASES {
            assert_eq!(ThemeLeaf::of(raw), None, "rejects override alias {raw}");
        }
    }

    #[test]
    fn recognizes_override_alias_raw() {
        for raw in OVERRIDE_ALIASES {
            assert!(
                ThemeLeaf::names_override(raw),
                "recognizes override alias {raw}"
            );
        }
    }

    #[test]
    fn does_not_recognize_raw_as_an_override_alias() {
        for raw in ["paper.css", "custom.min.css", "xcustom.css", "custom.yaml"] {
            assert!(
                !ThemeLeaf::names_override(raw),
                "does not recognize {raw} as an override alias"
            );
        }
    }

    // The JDK's `equalsIgnoreCase` folds U+017F to `S`. Kelvin sign U+212A folds only to `k` and
    // dotless i U+0131 only to `I`, which neither target holds. Recorded with JDK 25.0.2.
    #[test]
    fn override_alias_folds_long_s_like_the_jdk() {
        for raw in [
            "cu\u{17F}tom.css",
            "custom.c\u{17F}\u{17F}",
            "theme\u{17F}/custom.css",
        ] {
            assert!(ThemeLeaf::names_override(raw), "{raw}");
            assert_eq!(ThemeLeaf::of(raw), None, "{raw}");
        }
        for raw in [
            "custom.c\u{212A}s",
            "cu\u{131}tom.css",
            "custom.cs",
            "custom.css ",
        ] {
            assert!(!ThemeLeaf::names_override(raw), "{raw}");
        }
    }

    #[test]
    fn format_follows_the_suffix_of_raw() {
        for (raw, expected) in [
            ("paper.css", ThemeFormat::Css),
            ("themes/paper.css", ThemeFormat::Css),
            ("paper.yaml", ThemeFormat::TintedScheme),
            ("themes/paper.yaml", ThemeFormat::TintedScheme),
            ("paper.yml", ThemeFormat::TintedScheme),
            ("themes/paper.yml", ThemeFormat::TintedScheme),
        ] {
            let leaf = ThemeLeaf::of(raw).unwrap_or_else(|| panic!("{raw}"));
            assert_eq!(
                leaf.format(),
                expected,
                "format follows the suffix of {raw}"
            );
        }
    }

    #[test]
    fn selection_resolves_each_mode_and_bundled_selections_have_no_leaf() {
        let light = ThemeLeaf::of("paper.css").expect("Required value was null.");
        let dark = ThemeLeaf::of("night.css").expect("Required value was null.");
        let selection = ThemeSelection {
            light: Some(light.clone()),
            dark: Some(dark.clone()),
        };
        assert_eq!(selection.leaf(ThemeMode::Light), Some(&light));
        assert_eq!(selection.leaf(ThemeMode::Dark), Some(&dark));
        for mode in ThemeMode::ENTRIES {
            assert_eq!(ThemeSelection::BUNDLED.leaf(mode), None);
        }
    }

    #[test]
    fn builtins_resolve_the_complete_definition_for_each_mode() {
        let builtins = ThemeBuiltins {
            light: vec![1, 2],
            dark: vec![3, 4],
        };
        // Kotlin asserts the same array instance; here, the same buffer.
        assert!(std::ptr::eq(
            builtins.definition(ThemeMode::Light),
            builtins.light.as_slice()
        ));
        assert!(std::ptr::eq(
            builtins.definition(ThemeMode::Dark),
            builtins.dark.as_slice()
        ));
    }
}
