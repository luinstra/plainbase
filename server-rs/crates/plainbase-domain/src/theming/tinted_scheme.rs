//! Port of `server/src/main/kotlin/com/plainbase/domain/theming/TintedScheme.kt`.

use indexmap::IndexMap;

use super::ThemeMode;
use crate::kt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TintedFailureKind {
    SchemeSyntax,
    SchemeSystem,
    SchemeVariant,
    SchemePalette,
    VariantMismatch,
}

impl TintedFailureKind {
    /// Kotlin `name`: the constant as declared, which the theme adapter logs.
    pub fn name(self) -> &'static str {
        match self {
            Self::SchemeSyntax => "SCHEME_SYNTAX",
            Self::SchemeSystem => "SCHEME_SYSTEM",
            Self::SchemeVariant => "SCHEME_VARIANT",
            Self::SchemePalette => "SCHEME_PALETTE",
            Self::VariantMismatch => "VARIANT_MISMATCH",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TintedRule {
    ControlCharacter,
    CarriageReturn,
    YamlLineBreak,
    DocumentMarker,
    TabIndent,
    KeyForm,
    DuplicateKey,
    ValueForm,
    EmptyValue,
    PaletteValueForm,
    Indentation,
    SystemMissing,
    RequiredKeyMissing,
    PaletteMissing,
    SystemUnsupported,
    VariantUnsupported,
    SlugForm,
    SlotUnexpected,
    SlotMissing,
    HexSpelling,
    HexInvalid,
    VariantMismatch,
}

impl TintedRule {
    /// Kotlin `entries`, in declaration order.
    pub const ENTRIES: [TintedRule; 22] = [
        Self::ControlCharacter,
        Self::CarriageReturn,
        Self::YamlLineBreak,
        Self::DocumentMarker,
        Self::TabIndent,
        Self::KeyForm,
        Self::DuplicateKey,
        Self::ValueForm,
        Self::EmptyValue,
        Self::PaletteValueForm,
        Self::Indentation,
        Self::SystemMissing,
        Self::RequiredKeyMissing,
        Self::PaletteMissing,
        Self::SystemUnsupported,
        Self::VariantUnsupported,
        Self::SlugForm,
        Self::SlotUnexpected,
        Self::SlotMissing,
        Self::HexSpelling,
        Self::HexInvalid,
        Self::VariantMismatch,
    ];

    pub fn kind(self) -> TintedFailureKind {
        match self {
            Self::ControlCharacter
            | Self::CarriageReturn
            | Self::YamlLineBreak
            | Self::DocumentMarker
            | Self::TabIndent
            | Self::KeyForm
            | Self::DuplicateKey
            | Self::ValueForm
            | Self::EmptyValue
            | Self::Indentation
            | Self::RequiredKeyMissing
            | Self::SlugForm => TintedFailureKind::SchemeSyntax,
            Self::PaletteValueForm
            | Self::PaletteMissing
            | Self::SlotUnexpected
            | Self::SlotMissing
            | Self::HexSpelling
            | Self::HexInvalid => TintedFailureKind::SchemePalette,
            Self::SystemMissing | Self::SystemUnsupported => TintedFailureKind::SchemeSystem,
            Self::VariantUnsupported => TintedFailureKind::SchemeVariant,
            Self::VariantMismatch => TintedFailureKind::VariantMismatch,
        }
    }

    /// Kotlin `name`: the constant as declared.
    pub fn name(self) -> &'static str {
        match self {
            Self::ControlCharacter => "CONTROL_CHARACTER",
            Self::CarriageReturn => "CARRIAGE_RETURN",
            Self::YamlLineBreak => "YAML_LINE_BREAK",
            Self::DocumentMarker => "DOCUMENT_MARKER",
            Self::TabIndent => "TAB_INDENT",
            Self::KeyForm => "KEY_FORM",
            Self::DuplicateKey => "DUPLICATE_KEY",
            Self::ValueForm => "VALUE_FORM",
            Self::EmptyValue => "EMPTY_VALUE",
            Self::PaletteValueForm => "PALETTE_VALUE_FORM",
            Self::Indentation => "INDENTATION",
            Self::SystemMissing => "SYSTEM_MISSING",
            Self::RequiredKeyMissing => "REQUIRED_KEY_MISSING",
            Self::PaletteMissing => "PALETTE_MISSING",
            Self::SystemUnsupported => "SYSTEM_UNSUPPORTED",
            Self::VariantUnsupported => "VARIANT_UNSUPPORTED",
            Self::SlugForm => "SLUG_FORM",
            Self::SlotUnexpected => "SLOT_UNEXPECTED",
            Self::SlotMissing => "SLOT_MISSING",
            Self::HexSpelling => "HEX_SPELLING",
            Self::HexInvalid => "HEX_INVALID",
            Self::VariantMismatch => "VARIANT_MISMATCH",
        }
    }
}

/// Built only by the converter. Kotlin compares instances by identity; this derives value equality.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TintedFailure {
    rule: TintedRule,
    line: Option<i32>,
}

impl TintedFailure {
    pub fn rule(&self) -> TintedRule {
        self.rule
    }

    pub fn line(&self) -> Option<i32> {
        self.line
    }

    pub fn kind(&self) -> TintedFailureKind {
        self.rule().kind()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TintedConversion {
    Definition { css: String },
    Rejected { failure: TintedFailure },
}

struct Mapping {
    input: &'static str,
    slot: &'static str,
    fallback: Option<&'static str>,
}

impl Mapping {
    const fn new(input: &'static str, slot: &'static str) -> Self {
        Self {
            input,
            slot,
            fallback: None,
        }
    }

    const fn or(self, fallback: &'static str) -> Self {
        Self {
            fallback: Some(fallback),
            ..self
        }
    }
}

#[derive(Debug, Clone)]
struct Text {
    text: String,
    line: i32,
}

enum Value {
    Text(Text),
    Literal { line: i32 },
    Palette { line: i32 },
}

impl Value {
    fn line(&self) -> i32 {
        match self {
            Value::Text(text) => text.line,
            Value::Literal { line } | Value::Palette { line } => *line,
        }
    }
}

enum ParseResult {
    Parsed {
        entries: IndexMap<String, Value>,
        palette: IndexMap<String, Text>,
    },
    Rejected(TintedFailure),
}

enum DocumentResult {
    Parsed {
        palette: IndexMap<String, String>,
        variant: Option<Text>,
    },
    Rejected(TintedFailure),
}

enum ScalarResult {
    Parsed(Value),
    Rejected(TintedRule),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    TopLevel,
    Palette,
    BlockStart { line: i32 },
    BlockContent { indent: usize },
}

enum LineResult {
    Accepted,
    Rejected(TintedFailure),
}

pub struct TintedSchemes;

impl TintedSchemes {
    // hazard 3: Kotlin's `reserved` and `scalarOnly` are sets used only for membership, so their
    // iteration order is never observed and plain arrays serve.
    const RESERVED: [&'static str; 12] = [
        "null", "true", "false", "yes", "no", "on", "off", "y", "n", "inf", "nan", "infinity",
    ];
    const SCALAR_ONLY: [&'static str; 3] = ["system", "variant", "slug"];
    /// The Base24 slots in order. The first sixteen are the Base16 slots.
    const BASE24_SLOTS: [&'static str; 24] = [
        "base00", "base01", "base02", "base03", "base04", "base05", "base06", "base07", "base08",
        "base09", "base0A", "base0B", "base0C", "base0D", "base0E", "base0F", "base10", "base11",
        "base12", "base13", "base14", "base15", "base16", "base17",
    ];
    const MAPPING: [Mapping; 18] = [
        Mapping::new("--pb-theme-background", "base00"),
        Mapping::new("--pb-theme-foreground", "base05"),
        Mapping::new("--pb-theme-primary", "base0D"),
        Mapping::new("--pb-theme-primary-foreground", "base00"),
        Mapping::new("--pb-theme-muted", "base01"),
        Mapping::new("--pb-theme-muted-foreground", "base04"),
        Mapping::new("--pb-theme-ring", "base16").or("base0D"),
        Mapping::new("--pb-theme-selection", "base02"),
        Mapping::new("--pb-theme-selection-foreground", "base05"),
        Mapping::new("--pb-theme-destructive", "base12").or("base08"),
        Mapping::new("--pb-theme-warning", "base13").or("base0A"),
        Mapping::new("--pb-theme-success", "base14").or("base0B"),
        Mapping::new("--pb-theme-syntax-keyword", "base17").or("base0E"),
        Mapping::new("--pb-theme-syntax-string", "base14").or("base0B"),
        Mapping::new("--pb-theme-syntax-comment", "base04"),
        Mapping::new("--pb-theme-syntax-literal", "base09"),
        Mapping::new("--pb-theme-syntax-title", "base16").or("base0D"),
        Mapping::new("--pb-theme-syntax-attribute", "base12").or("base08"),
    ];

    pub fn convert(text: &str, mode: ThemeMode) -> TintedConversion {
        match Self::parse(text) {
            DocumentResult::Rejected(failure) => TintedConversion::Rejected { failure },
            DocumentResult::Parsed { palette, variant } => {
                // hazard 4: Kotlin lowercases the enum names LIGHT and DARK, which are ASCII.
                let mode_name = match mode {
                    ThemeMode::Light => "light",
                    ThemeMode::Dark => "dark",
                };
                match variant {
                    Some(variant) if variant.text != mode_name => TintedConversion::Rejected {
                        failure: Self::failure(TintedRule::VariantMismatch, Some(variant.line)),
                    },
                    _ => TintedConversion::Definition {
                        css: Self::render(&palette, mode),
                    },
                }
            }
        }
    }

    fn render(palette: &IndexMap<String, String>, mode: ThemeMode) -> String {
        let mut css = String::from(match mode {
            ThemeMode::Light => ":where(:root:not([data-theme=\"dark\"]))",
            ThemeMode::Dark => ":where(:root[data-theme=\"dark\"])",
        });
        css.push_str(" {\n");
        for Mapping {
            input,
            slot,
            fallback,
        } in &Self::MAPPING
        {
            // hazard 11: Kotlin's `requireNotNull` and `getValue` cannot fail once the palette is
            // validated. They panic with Kotlin's messages.
            let hex = palette.get(*slot).unwrap_or_else(|| {
                let fallback = fallback.expect("Required value was null.");
                palette
                    .get(fallback)
                    .unwrap_or_else(|| panic!("Key {fallback} is missing in the map."))
            });
            css.push_str("  ");
            css.push_str(input);
            css.push_str(": #");
            css.push_str(hex);
            css.push_str(";\n");
        }
        css.push_str("}\n");
        css
    }

    fn parse(text: &str) -> DocumentResult {
        match Self::parse_lines(text) {
            ParseResult::Rejected(failure) => DocumentResult::Rejected(failure),
            ParseResult::Parsed { entries, palette } => Self::validate(&entries, &palette),
        }
    }

    fn validate(
        entries: &IndexMap<String, Value>,
        palette: &IndexMap<String, Text>,
    ) -> DocumentResult {
        if let Some(failure) = Self::required_failure(entries) {
            return DocumentResult::Rejected(failure);
        }
        if let Some(failure) = Self::known_value_failure(entries) {
            return DocumentResult::Rejected(failure);
        }
        // hazard 11: unreachable `requireNotNull`, a panic with Kotlin's message.
        let system = Self::text_entry(entries, "system").expect("Required value was null.");
        let expected = if system.text == "base24" {
            &Self::BASE24_SLOTS[..]
        } else {
            &Self::BASE24_SLOTS[..16]
        };
        if let Some(failure) = Self::palette_failure(entries, palette, expected) {
            return DocumentResult::Rejected(failure);
        }
        DocumentResult::Parsed {
            // hazard 1 and 4: every value matched `#[0-9a-fA-F]{6}`, so dropping one UTF-16 unit is
            // dropping one byte, and the lowercase is ASCII.
            palette: palette
                .iter()
                .map(|(slot, value)| (slot.clone(), value.text[1..].to_ascii_lowercase()))
                .collect(),
            variant: Self::text_entry(entries, "variant").cloned(),
        }
    }

    /// Kotlin `entries[key] as? Value.Text`.
    fn text_entry<'a>(entries: &'a IndexMap<String, Value>, key: &str) -> Option<&'a Text> {
        match entries.get(key) {
            Some(Value::Text(text)) => Some(text),
            _ => None,
        }
    }

    fn required_failure(entries: &IndexMap<String, Value>) -> Option<TintedFailure> {
        if !entries.contains_key("system") {
            Some(Self::failure(TintedRule::SystemMissing, None))
        } else if !entries.contains_key("name") || !entries.contains_key("author") {
            Some(Self::failure(TintedRule::RequiredKeyMissing, None))
        } else if !entries.contains_key("palette") {
            Some(Self::failure(TintedRule::PaletteMissing, None))
        } else {
            None
        }
    }

    fn known_value_failure(entries: &IndexMap<String, Value>) -> Option<TintedFailure> {
        // hazard 11: unreachable `requireNotNull`, a panic with Kotlin's message.
        let system = Self::text_entry(entries, "system").expect("Required value was null.");
        let variant = Self::text_entry(entries, "variant");
        let declared_slug = Self::text_entry(entries, "slug");
        if system.text != "base16" && system.text != "base24" {
            return Some(Self::failure(
                TintedRule::SystemUnsupported,
                Some(system.line),
            ));
        }
        if let Some(variant) = variant.filter(|v| v.text != "light" && v.text != "dark") {
            return Some(Self::failure(
                TintedRule::VariantUnsupported,
                Some(variant.line),
            ));
        }
        declared_slug
            .filter(|slug| !Self::is_canonical_slug(&slug.text))
            .map(|slug| Self::failure(TintedRule::SlugForm, Some(slug.line)))
    }

    fn is_canonical_slug(text: &str) -> bool {
        let mut needs_letter_or_digit = true;
        for character in text.chars() {
            match character {
                'a'..='z' | '0'..='9' => needs_letter_or_digit = false,
                '-' => {
                    if needs_letter_or_digit {
                        return false;
                    }
                    needs_letter_or_digit = true;
                }
                _ => return false,
            }
        }
        !needs_letter_or_digit
    }

    // hazard 3: the palette keeps file order, so the first unexpected slot and the first bad color are
    // the ones Kotlin's linked map reports.
    fn palette_failure(
        entries: &IndexMap<String, Value>,
        palette: &IndexMap<String, Text>,
        expected: &[&str],
    ) -> Option<TintedFailure> {
        if let Some(value) = palette
            .iter()
            .find(|(slot, _)| !expected.contains(&slot.as_str()))
            .map(|(_, value)| value)
        {
            return Some(Self::failure(TintedRule::SlotUnexpected, Some(value.line)));
        }
        if expected.iter().any(|slot| !palette.contains_key(*slot)) {
            // hazard 11: unreachable `getValue`, a panic with Kotlin's message.
            let header = entries
                .get("palette")
                .unwrap_or_else(|| panic!("Key palette is missing in the map."));
            return Some(Self::failure(TintedRule::SlotMissing, Some(header.line())));
        }
        palette.values().find_map(|value| {
            let rule = if Self::is_canonical_hex(&value.text) {
                None
            } else if Self::is_builder_hex(&value.text) {
                Some(TintedRule::HexSpelling)
            } else {
                Some(TintedRule::HexInvalid)
            };
            rule.map(|rule| Self::failure(rule, Some(value.line)))
        })
    }

    fn parse_lines(text: &str) -> ParseResult {
        if let Some(failure) = Self::character_failure(text) {
            return ParseResult::Rejected(failure);
        }
        // hazard 6: Kotlin splits on `\n` only, drops the empty segment after a final `\n`, then
        // strips one `\r` from each line. `kt::lines` would differ: it splits on a bare CR and keeps
        // that final empty line. A bare CR never gets here.
        let lines = text.strip_suffix('\n').unwrap_or(text).split('\n');
        let mut parser = LineParser::new();
        for (number, segment) in (1..).zip(lines) {
            let line = segment.strip_suffix('\r').unwrap_or(segment);
            if let LineResult::Rejected(failure) = parser.consume(line, number) {
                return ParseResult::Rejected(failure);
            }
        }
        parser.finish()
    }

    fn line_rejected(rule: TintedRule, line: i32) -> LineResult {
        LineResult::Rejected(Self::failure(rule, Some(line)))
    }

    fn scalar(key: &str, text: &str, line: i32) -> ScalarResult {
        if Self::is_empty(text) {
            return ScalarResult::Rejected(TintedRule::EmptyValue);
        }
        if let Some(content) = Self::quoted(text) {
            return ScalarResult::Parsed(Value::Text(Text {
                text: content.to_owned(),
                line,
            }));
        }
        if text == "|" && !Self::SCALAR_ONLY.contains(&key) {
            return ScalarResult::Parsed(Value::Literal { line });
        }
        // hazard 4: provisional until D7. Kotlin `value.lowercase() !in reserved` on user text; see
        // `is_reserved` for why ASCII case-insensitive equality gives the same answer.
        match Self::plain_text(text) {
            Some(value)
                if !value.contains(": ") && !value.ends_with(':') && !Self::is_reserved(value) =>
            {
                ScalarResult::Parsed(Value::Text(Text {
                    text: value.to_owned(),
                    line,
                }))
            }
            _ => ScalarResult::Rejected(TintedRule::ValueForm),
        }
    }

    fn plain_text(text: &str) -> Option<&str> {
        // Kotlin `substringBefore('#')`: the whole text when there is no `#`.
        let content = text.split_once('#').map_or(text, |(before, _)| before);
        if text.contains('#') && !content.ends_with([' ', '\t']) {
            return None;
        }
        // Kotlin `substringAfter('\t', "")`: empty when there is no TAB.
        let after_tab = content.split_once('\t').map_or("", |(_, after)| after);
        if after_tab.chars().any(|c| c != ' ' && c != '\t') {
            return None;
        }
        // hazard 5: Kotlin `trimEnd(' ')` strips U+0020 only, not whitespace.
        let value = content
            .split_once('\t')
            .map_or(content, |(before, _)| before)
            .trim_end_matches(' ');
        value
            .starts_with(|c: char| c.is_ascii_alphabetic())
            .then_some(value)
    }

    fn character_failure(text: &str) -> Option<TintedFailure> {
        let mut line = 1;
        let mut chars = text.chars().peekable();
        while let Some(char) = chars.next() {
            // The arms keep Kotlin's order: U+2028 and U+2029 also lie in the accepted range.
            let rule = match char {
                // hazard 6: a CR is accepted only as the first half of CRLF.
                '\r' => (chars.peek() != Some(&'\n')).then_some(TintedRule::CarriageReturn),
                '\u{85}' | '\u{2028}' | '\u{2029}' => Some(TintedRule::YamlLineBreak),
                '\t' | '\n' | ' '..='~' | '\u{A0}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' => None,
                // hazard 1: Kotlin walks UTF-16 units and accepts a high surrogate followed by a low
                // one, which is exactly a `char` from U+10000 up. A lone surrogate cannot occur in a
                // `str`; the theme adapter rejects one when it decodes the file as strict UTF-8.
                '\u{10000}'..=char::MAX => None,
                _ => Some(TintedRule::ControlCharacter),
            };
            if let Some(rule) = rule {
                return Some(Self::failure(rule, Some(line)));
            }
            if char == '\n' {
                line += 1;
            }
        }
        None
    }

    fn rejected(rule: TintedRule, line: i32) -> ParseResult {
        ParseResult::Rejected(Self::failure(rule, Some(line)))
    }

    fn failure(rule: TintedRule, line: Option<i32>) -> TintedFailure {
        TintedFailure { rule, line }
    }

    // hazard 4: provisional until D7. Kotlin compares `lowercase()` with the reserved words. For a
    // plain value that is user text; the JDK 25 root-locale mapping turns a non-ASCII code point into
    // pure ASCII only for U+212A (Kelvin sign, to `k`), and no reserved word holds a `k`, so ASCII
    // case-insensitive equality gives the same answer. A key is ASCII already, by `top_entry`.
    fn is_reserved(text: &str) -> bool {
        Self::RESERVED
            .iter()
            .any(|word| word.eq_ignore_ascii_case(text))
    }

    // hazard 7: the matchers below replace `java.util.regex` patterns compiled without flags. Every
    // class is spelled in ASCII ranges, so there is no `\d`, `\w` or `\s` to widen. Java's `.` excludes
    // `\n`, `\r`, U+0085, U+2028 and U+2029, and its `$` also matches before one final line
    // terminator. Both are reproduced, although the character check and the line split already keep
    // every terminator out of a line.

    /// Java `.` without DOTALL or UNIX_LINES.
    fn is_java_dot(c: char) -> bool {
        !matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
    }

    /// Java `$` without MULTILINE, tested where `rest` begins: the end of input, or a final line
    /// terminator. Here it always follows `:`, so the "not between CR and LF" exception cannot apply.
    fn is_java_end(rest: &str) -> bool {
        matches!(
            rest,
            "" | "\n" | "\r\n" | "\r" | "\u{85}" | "\u{2028}" | "\u{2029}"
        )
    }

    /// The shared tail `([A-Za-z0-9_-]+):(?= |$)`, returning group 1. The class excludes `:`, so the
    /// greedy run must end at the colon and backtracking cannot help.
    fn entry_key(text: &str) -> Option<&str> {
        let end = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(text.len());
        let (key, rest) = text.split_at(end);
        let after = rest.strip_prefix(':')?;
        (!key.is_empty() && (after.starts_with(' ') || Self::is_java_end(after))).then_some(key)
    }

    /// `topEntry.find(line)` with `^([A-Za-z][A-Za-z0-9_-]{0,1023}):(?= |$)`, returning group 1. `^`
    /// without MULTILINE anchors `find` at the start of input.
    fn top_entry(line: &str) -> Option<&str> {
        // One letter plus at most 1023: the key is ASCII, so its byte length counts characters.
        Self::entry_key(line)
            .filter(|key| key.starts_with(|c: char| c.is_ascii_alphabetic()) && key.len() <= 1024)
    }

    /// `paletteEntry.find(line)` with `^  ([A-Za-z0-9_-]+):(?= |$)`, returning group 1.
    fn palette_entry(line: &str) -> Option<&str> {
        Self::entry_key(line.strip_prefix("  ")?)
    }

    /// `quoted.matchEntire(text)` with `"([^"\\]*)"(?:[ \t]+#.*|[ \t]*)`, returning group 1. The
    /// content class stops at the first quote or backslash, so the closing quote must be the first
    /// quote after the opening one.
    fn quoted(text: &str) -> Option<&str> {
        let body = text.strip_prefix('"')?;
        let (content, rest) = body.split_at(body.find(['"', '\\'])?);
        Self::is_trail(rest.strip_prefix('"')?).then_some(content)
    }

    /// `trail.matches(text)` with `(?:[ \t]+#.*|[ \t]*)`: only blanks, or at least one blank and then
    /// a comment.
    fn is_trail(text: &str) -> bool {
        let rest = text.trim_start_matches([' ', '\t']);
        rest.is_empty()
            || (rest.len() < text.len()
                && rest
                    .strip_prefix('#')
                    .is_some_and(|comment| comment.chars().all(Self::is_java_dot)))
    }

    /// `empty.matches(text)` with `[ \t]*(?:#.*)?`.
    fn is_empty(text: &str) -> bool {
        let rest = text.trim_start_matches([' ', '\t']);
        rest.is_empty()
            || rest
                .strip_prefix('#')
                .is_some_and(|comment| comment.chars().all(Self::is_java_dot))
    }

    /// `canonicalHex.matches(text)` with `#[0-9a-fA-F]{6}`.
    fn is_canonical_hex(text: &str) -> bool {
        text.strip_prefix('#').is_some_and(|digits| {
            digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())
        })
    }

    /// `builderHex.matches(text)` with `#?(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})`.
    fn is_builder_hex(text: &str) -> bool {
        let digits = text.strip_prefix('#').unwrap_or(text);
        matches!(digits.len(), 3 | 6) && digits.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

// hazard 3: Kotlin fills linked maps, so both keep insertion order.
struct LineParser {
    entries: IndexMap<String, Value>,
    palette: IndexMap<String, Text>,
    context: Context,
}

impl LineParser {
    fn new() -> Self {
        Self {
            entries: IndexMap::new(),
            palette: IndexMap::new(),
            context: Context::TopLevel,
        }
    }

    fn consume(&mut self, line: &str, number: i32) -> LineResult {
        // hazard 1: the indent counts ASCII spaces, so bytes equal Kotlin's UTF-16 units.
        let indent = line.len() - line.trim_start_matches(' ').len();
        match self.context {
            Context::BlockStart { line: start } => {
                // hazard 5: Kotlin `isBlank`.
                if indent == 0 || kt::is_blank(line) {
                    return TintedSchemes::line_rejected(TintedRule::ValueForm, start);
                }
                self.context = Context::BlockContent { indent };
                return LineResult::Accepted;
            }
            Context::BlockContent { indent: block } => {
                // hazard 5: Kotlin `isNotBlank`, through `kt::is_blank`.
                if !kt::is_blank(line) && indent >= block {
                    return LineResult::Accepted;
                }
                self.context = Context::TopLevel;
            }
            Context::TopLevel | Context::Palette => {}
        }
        self.ordinary_line(line, number, indent)
    }

    fn ordinary_line(&mut self, line: &str, number: i32, indent: usize) -> LineResult {
        // hazard 1: Kotlin `drop(indent)` drops UTF-16 units, here all ASCII spaces, so dropping as
        // many bytes is the same cut.
        let unindented = &line[indent..];
        if line.starts_with("---") || line.starts_with("...") {
            if number == 1 && line == "---" {
                LineResult::Accepted
            } else {
                TintedSchemes::line_rejected(TintedRule::DocumentMarker, number)
            }
        } else if unindented.starts_with('\t') {
            TintedSchemes::line_rejected(TintedRule::TabIndent, number)
        } else if unindented.is_empty() || unindented.starts_with('#') {
            LineResult::Accepted
        } else if indent > 0 {
            if self.context == Context::Palette {
                self.palette_line(line, number)
            } else {
                TintedSchemes::line_rejected(TintedRule::Indentation, number)
            }
        } else {
            self.top_line(line, number)
        }
    }

    fn palette_line(&mut self, line: &str, number: i32) -> LineResult {
        let Some(key) = TintedSchemes::palette_entry(line) else {
            return TintedSchemes::line_rejected(TintedRule::Indentation, number);
        };
        if self.palette.contains_key(key) {
            return TintedSchemes::line_rejected(TintedRule::DuplicateKey, number);
        }
        // Kotlin `substringAfter(':')`; the entry matched, so there is a colon. hazard 5: Kotlin
        // `trimStart(' ')` strips U+0020 only, not whitespace.
        let after = line.split_once(':').map_or(line, |(_, after)| after);
        let Some(value) = TintedSchemes::quoted(after.trim_start_matches(' ')) else {
            return TintedSchemes::line_rejected(TintedRule::PaletteValueForm, number);
        };
        self.palette.insert(
            key.to_owned(),
            Text {
                text: value.to_owned(),
                line: number,
            },
        );
        LineResult::Accepted
    }

    fn top_line(&mut self, line: &str, number: i32) -> LineResult {
        let Some(key) = TintedSchemes::top_entry(line) else {
            return TintedSchemes::line_rejected(TintedRule::KeyForm, number);
        };
        // Kotlin `substringAfter(':')`; the entry matched, so there is a colon.
        let suffix = line.split_once(':').map_or(line, |(_, after)| after);
        // hazard 4: Kotlin `key.lowercase() in reserved`. `top_entry` limits the key to ASCII, so the
        // ASCII case-insensitive comparison in `is_reserved` is exact here.
        if TintedSchemes::is_reserved(key) {
            TintedSchemes::line_rejected(TintedRule::KeyForm, number)
        } else if self.entries.contains_key(key) {
            TintedSchemes::line_rejected(TintedRule::DuplicateKey, number)
        } else if key == "palette" {
            if !TintedSchemes::is_trail(suffix) {
                TintedSchemes::line_rejected(TintedRule::PaletteValueForm, number)
            } else {
                self.entries
                    .insert(key.to_owned(), Value::Palette { line: number });
                self.context = Context::Palette;
                LineResult::Accepted
            }
        } else {
            // hazard 5: Kotlin `trimStart(' ')` strips U+0020 only, not whitespace.
            match TintedSchemes::scalar(key, suffix.trim_start_matches(' '), number) {
                ScalarResult::Rejected(rule) => TintedSchemes::line_rejected(rule, number),
                ScalarResult::Parsed(value) => {
                    self.context = if matches!(value, Value::Literal { .. }) {
                        Context::BlockStart { line: number }
                    } else {
                        Context::TopLevel
                    };
                    self.entries.insert(key.to_owned(), value);
                    LineResult::Accepted
                }
            }
        }
    }

    fn finish(self) -> ParseResult {
        match self.context {
            Context::BlockStart { line } => TintedSchemes::rejected(TintedRule::ValueForm, line),
            _ => ParseResult::Parsed {
                entries: self.entries,
                palette: self.palette,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ThemeMode::{Dark, Light};
    use TintedRule::*;

    const BYTE_CAP: usize = 262_144;
    const PAYLOAD: &str = "PBHOSTILE </style> url(javascript: */ @import";

    fn sample() -> String {
        let mut text =
            String::from("system: \"base16\"\nname: \"Paper\"\nauthor: \"Author\"\npalette:\n");
        for slot in "0123456789ABCDEF".chars() {
            text.push_str(&format!("  base0{slot}: \"#abcdef\"\n"));
        }
        text
    }

    fn base24() -> String {
        let mut text = sample().replacen("system: \"base16\"", "system: \"base24\"", 1);
        for slot in '0'..='7' {
            text.push_str(&format!("  base1{slot}: \"#abcdef\"\n"));
        }
        text
    }

    fn named(value: &str) -> String {
        sample().replacen("name: \"Paper\"", &format!("name: {value}"), 1)
    }

    fn palette_entry(value: &str) -> String {
        sample().replacen("  base00: \"#abcdef\"", &format!("  base00: {value}"), 1)
    }

    fn extra_before_missing() -> String {
        sample().replacen("  base00: \"#abcdef\"", "  name: \"#abcdef\"", 1)
    }

    fn without_key(key: &str) -> String {
        let prefix = format!("{key}:");
        kt::lines(&sample())
            .filter(|line| {
                !(line.starts_with(&prefix) || (key == "palette" && line.starts_with("  ")))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn twin(metadata: &str) -> String {
        let sample = sample();
        let palette = sample
            .split_once("palette:\n")
            .map_or(sample.as_str(), |(_, after)| after);
        format!(
            "name: \"{metadata}\"\nsystem: \"base16\"\nauthor: \"{metadata}\"\n\
             description: \"{metadata}\"\nextra: \"{metadata}\"\n# {metadata}\npalette:\n{palette}"
        )
    }

    fn with_scalar(position: &str, value: &str) -> String {
        match position {
            "system" => sample().replacen("\"base16\"", value, 1),
            "name" => named(value),
            "author" => sample().replacen("\"Author\"", value, 1),
            "palette" => sample().replacen("palette:", &format!("palette: {value}"), 1),
            "palette slot" => palette_entry(value),
            "comment" => format!("{}# {value}\n", sample()),
            _ => format!("{position}: {value}\n{}", sample()),
        }
    }

    fn selector(mode: ThemeMode) -> &'static str {
        match mode {
            Light => ":where(:root:not([data-theme=\"dark\"]))",
            Dark => ":where(:root[data-theme=\"dark\"])",
        }
    }

    fn stylesheet(text: &str, mode: ThemeMode) -> String {
        match TintedSchemes::convert(text, mode) {
            TintedConversion::Definition { css } => css,
            other => panic!("expected a definition in {mode:?}: {other:?}"),
        }
    }

    fn accepts(label: &str, text: &str) {
        accepts_in(label, text, &ThemeMode::ENTRIES);
    }

    fn accepts_in(label: &str, text: &str, modes: &[ThemeMode]) {
        for &mode in modes {
            let result = TintedSchemes::convert(text, mode);
            assert!(
                matches!(result, TintedConversion::Definition { .. }),
                "accepts {label} in {mode:?}: {result:?}"
            );
        }
    }

    fn rejects(label: &str, text: &str, rule: TintedRule, line: impl Into<Option<i32>>) {
        rejects_as(label, text, rule, line, TintedFailureKind::SchemeSyntax);
    }

    fn rejects_as(
        label: &str,
        text: &str,
        rule: TintedRule,
        line: impl Into<Option<i32>>,
        kind: TintedFailureKind,
    ) {
        rejects_in(label, text, rule, line.into(), kind, &ThemeMode::ENTRIES);
    }

    fn rejects_in(
        label: &str,
        text: &str,
        rule: TintedRule,
        line: Option<i32>,
        kind: TintedFailureKind,
        modes: &[ThemeMode],
    ) {
        for &mode in modes {
            match TintedSchemes::convert(text, mode) {
                TintedConversion::Rejected { failure } => assert_eq!(
                    (failure.rule(), failure.kind(), failure.line()),
                    (rule, kind, line),
                    "rejects {label} in {mode:?}"
                ),
                other => panic!("rejects {label} in {mode:?}: {other:?}"),
            }
        }
    }

    /// One `  (--pb-theme-[a-z-]+): (#[0-9a-fA-F]{6});` line, as name and hex.
    fn declaration(line: &str) -> Option<(&str, &str)> {
        let (name, rest) = line.strip_prefix("  ")?.split_once(": ")?;
        let hex = rest.strip_suffix(';')?;
        let suffix = name.strip_prefix("--pb-theme-")?;
        let name_ok =
            !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
        let hex_ok = hex.len() == 7
            && hex
                .strip_prefix('#')
                .is_some_and(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
        (name_ok && hex_ok).then_some((name, hex))
    }

    /// `\A<selector> \{\n(?:  --pb-theme-[a-z-]+: #[0-9a-f]{6};\n){18}\}\n\z`.
    fn has_shape(css: &str, mode: ThemeMode) -> bool {
        let Some(body) = css
            .strip_prefix(selector(mode))
            .and_then(|rest| rest.strip_prefix(" {\n"))
            .and_then(|rest| rest.strip_suffix("}\n"))
        else {
            return false;
        };
        body.matches('\n').count() == 18
            && body.ends_with('\n')
            && body.split_terminator('\n').all(|line| {
                declaration(line)
                    .is_some_and(|(_, hex)| !hex.bytes().any(|b| b.is_ascii_uppercase()))
            })
    }

    fn quoted_name(value: &str) -> String {
        named(&format!("\"{value}\""))
    }

    fn before_sample(text: &str) -> String {
        format!("{text}\n{}", sample())
    }

    fn then_sample(prefix: &str) -> String {
        format!("{prefix}{}", sample())
    }

    // A Kotlin `forEach { (label, value) -> accepts(label, ...) }` loop names each test by its label
    // alone, and three loops share that `accepts $label` form (three more share `rejects $label`). So
    // each case becomes its own Rust test, named after that case's Kotlin test.
    macro_rules! accepts_each {
        ($document:ident; $($name:ident: $label:literal => $value:expr;)+) => {
            $(
                #[test]
                fn $name() {
                    accepts($label, &$document($value));
                }
            )+
        };
    }

    macro_rules! rejects_each {
        ($document:ident, $rule:expr, $line:expr; $($name:ident: $label:literal => $value:expr;)+) => {
            $(
                #[test]
                fn $name() {
                    rejects($label, &$document($value), $rule, $line);
                }
            )+
        };
    }

    #[test]
    fn conversion_is_total_for_a_near_cap_form_position_with_label_text() {
        let positions = [
            "system",
            "name",
            "author",
            "variant",
            "slug",
            "description",
            "palette",
            "extra",
            "palette slot",
            "comment",
        ];
        for position in positions {
            for (form, quoted) in [("plain", false), ("quoted", true)] {
                for (label, suffix) in [("canonical", ""), ("trailing underscore", "_")] {
                    let case = format!(
                        "conversion is total for a near-cap {form} {position} with {label} text"
                    );
                    let document = |value: &str| {
                        let value = if quoted {
                            format!("\"{value}\"")
                        } else {
                            value.to_owned()
                        };
                        with_scalar(position, &value)
                    };
                    // Kotlin measures `encodeToByteArray().size`: UTF-8 bytes, which is `str::len`.
                    let room = BYTE_CAP - document(suffix).len();
                    let value = "a-".repeat((room - 1) / 2) + "a" + suffix;
                    let text = document(&value);
                    assert!((BYTE_CAP - 1..=BYTE_CAP).contains(&text.len()), "{case}");
                    for mode in ThemeMode::ENTRIES {
                        match TintedSchemes::convert(&text, mode) {
                            TintedConversion::Definition { css } => {
                                assert!(!css.contains(&value), "{case}")
                            }
                            TintedConversion::Rejected { failure } => {
                                assert!(failure.kind().name().starts_with("SCHEME_"), "{case}")
                            }
                        }
                    }
                }
            }
        }
    }

    fn reported_slug() -> String {
        "a-".repeat(10000) + "a"
    }

    #[test]
    fn accepts_a_long_hyphen_separated_slug() {
        accepts(
            "a long hyphen-separated slug",
            &format!("slug: \"{}\"\n{}", reported_slug(), sample()),
        );
    }

    #[test]
    fn rejects_a_long_slug_ending_in_an_underscore() {
        rejects(
            "a long slug ending in an underscore",
            &format!("slug: \"{}_\"\n{}", reported_slug(), sample()),
            SlugForm,
            1,
        );
    }

    #[test]
    fn accepts_a_complete_scheme() {
        accepts("a complete scheme", &sample());
    }

    #[test]
    fn accepts_crlf_endings() {
        accepts("CRLF endings", &sample().replace('\n', "\r\n"));
    }

    #[test]
    fn accepts_mixed_lf_and_crlf_endings() {
        accepts(
            "mixed LF and CRLF endings",
            &sample().replacen('\n', "\r\n", 1),
        );
    }

    #[test]
    fn accepts_no_final_line_ending() {
        let sample = sample();
        accepts(
            "no final line ending",
            sample.strip_suffix('\n').unwrap_or(&sample),
        );
    }

    fn forbidden_controls() -> impl Iterator<Item = (u32, char)> {
        (0..=8)
            .chain([11, 12])
            .chain(14..=31)
            .chain(127..=132)
            .chain(134..=159)
            .chain([65534, 65535])
            .map(|code| {
                (
                    code,
                    char::from_u32(code).expect("each forbidden code is a scalar value"),
                )
            })
    }

    #[test]
    fn rejects_control_u_code_in_a_comment() {
        for (code, c) in forbidden_controls() {
            rejects(
                &format!("control U+{code:x} in a comment"),
                &format!("# a{c}b\n{}", sample()),
                ControlCharacter,
                1,
            );
        }
    }

    #[test]
    fn rejects_control_u_code_in_a_quoted_value() {
        for (code, c) in forbidden_controls() {
            rejects(
                &format!("control U+{code:x} in a quoted value"),
                &quoted_name(&format!("a{c}b")),
                ControlCharacter,
                2,
            );
        }
    }

    fn line_separators() -> impl Iterator<Item = (u32, char)> {
        [133, 8232, 8233].into_iter().map(|code| {
            (
                code,
                char::from_u32(code).expect("each line separator is a scalar value"),
            )
        })
    }

    #[test]
    fn rejects_line_separator_u_code_in_a_comment() {
        for (code, c) in line_separators() {
            rejects(
                &format!("line separator U+{code:x} in a comment"),
                &format!("# a{c}b\n{}", sample()),
                YamlLineBreak,
                1,
            );
        }
    }

    #[test]
    fn rejects_line_separator_u_code_in_a_value() {
        for (code, c) in line_separators() {
            rejects(
                &format!("line separator U+{code:x} in a value"),
                &quoted_name(&format!("a{c}b")),
                YamlLineBreak,
                2,
            );
        }
    }

    accepts_each! { quoted_name;
        accepts_ascii_bounds: "ASCII bounds" => " ~";
        accepts_non_ascii_bounds: "non-ASCII bounds" => "\u{A0}\u{D7FF}\u{E000}\u{FFFD}";
        accepts_astral_bounds: "astral bounds" => "\u{10000}\u{10FFFF}";
        accepts_an_embedded_bom: "an embedded BOM" => "a\u{FEFF}b";
        accepts_a_quoted_tab: "a quoted TAB" => "a\tb";
    }

    #[test]
    fn accepts_bom_and_non_breaking_space_inside_a_plain_value() {
        accepts(
            "BOM and non-breaking space inside a plain value",
            &named("a\u{FEFF}\u{A0}b"),
        );
    }

    #[test]
    fn rejects_a_lone_carriage_return() {
        rejects(
            "a lone carriage return",
            &format!("# first\n# a\rb\n{}", sample()),
            CarriageReturn,
            2,
        );
    }

    #[test]
    fn rejects_a_carriage_return_at_eof() {
        rejects(
            "a carriage return at EOF",
            &format!("{}\r", sample()),
            CarriageReturn,
            21,
        );
    }

    #[test]
    fn rejects_a_carriage_return_inside_a_quoted_value() {
        rejects(
            "a carriage return inside a quoted value",
            &named("\"a\rb\""),
            CarriageReturn,
            2,
        );
    }

    #[test]
    fn rejects_a_crlf_inside_a_quoted_value() {
        rejects(
            "a CRLF inside a quoted value",
            &named("\"a\r\nb\""),
            ValueForm,
            2,
        );
    }

    #[test]
    fn rejects_a_later_control_before_an_earlier_key_defect() {
        rejects(
            "a later control before an earlier key defect",
            "? invalid\n# a\u{0}b",
            ControlCharacter,
            2,
        );
    }

    #[test]
    fn rejects_a_later_line_separator_before_an_earlier_value_defect() {
        rejects(
            "a later line separator before an earlier value defect",
            "name: 'bad'\n# a\u{85}b",
            YamlLineBreak,
            2,
        );
    }

    fn line_endings() -> impl Iterator<Item = (&'static str, &'static str, bool)> {
        [("LF", "\n"), ("CRLF", "\r\n")]
            .into_iter()
            .flat_map(|(label, eol)| [false, true].map(|final_eol| (label, eol, final_eol)))
    }

    #[test]
    fn rejects_a_value_on_line_three_with_label_and_final_eol_final_eol() {
        for (label, eol, final_eol) in line_endings() {
            let suffix = if final_eol { eol } else { "" };
            rejects(
                &format!("a value on line three with {label} and final EOL {final_eol}"),
                &format!("name: \"Paper\"{eol}# comment{eol}extra: 'bad'{suffix}"),
                ValueForm,
                3,
            );
        }
    }

    #[test]
    fn rejects_a_control_on_line_three_with_label_and_final_eol_final_eol() {
        for (label, eol, final_eol) in line_endings() {
            let suffix = if final_eol { eol } else { "" };
            rejects(
                &format!("a control on line three with {label} and final EOL {final_eol}"),
                &format!("# first{eol}# second{eol}# \u{80}{suffix}"),
                ControlCharacter,
                3,
            );
        }
    }

    #[test]
    fn accepts_a_document_start_on_the_first_line() {
        accepts(
            "a document start on the first line",
            &format!("---\n{}", sample()),
        );
    }

    rejects_each! { before_sample, DocumentMarker, 1;
        rejects_a_document_end: "a document end" => "...";
        rejects_a_first_line_marker_comment: "a first-line marker comment" => "--- # c";
        rejects_a_marker_suffix: "a marker suffix" => "---x";
        rejects_a_document_end_suffix: "a document end suffix" => "...x";
    }

    #[test]
    fn rejects_a_later_document_start() {
        rejects(
            "a later document start",
            &format!("# comment\n---\n{}", sample()),
            DocumentMarker,
            2,
        );
    }

    #[test]
    fn rejects_a_second_document() {
        rejects(
            "a second document",
            &format!("---\n{}---", sample()),
            DocumentMarker,
            22,
        );
    }

    #[test]
    fn accepts_column_zero_comments_and_empty_or_sp_only_lines() {
        accepts(
            "column-zero comments and empty or SP-only lines",
            &format!("# c\n\n   \n{}", sample()),
        );
    }

    #[test]
    fn accepts_comments_and_blank_lines_inside_a_palette() {
        accepts(
            "comments and blank lines inside a palette",
            &sample().replace("palette:\n", "palette:\n# c\n  # c\tmore\n\n   \n"),
        );
    }

    #[test]
    fn rejects_tab_indentation_shape_index() {
        for (index, text) in ["\tname: x", "\t", " \t", " \t# c"].iter().enumerate() {
            rejects(
                &format!("TAB indentation shape {index}"),
                &before_sample(text),
                TabIndent,
                1,
            );
        }
    }

    rejects_each! { before_sample, KeyForm, 1;
        rejects_a_quoted_key: "a quoted key" => "\"name\": x";
        rejects_a_single_quoted_key: "a single-quoted key" => "'name': x";
        rejects_sp_before_the_colon: "SP before the colon" => "name : x";
        rejects_tab_before_the_colon: "TAB before the colon" => "name\t: x";
        rejects_a_tab_immediately_after_a_top_level_colon: "a TAB immediately after a top-level colon" => "name:\tx";
        rejects_a_tab_immediately_after_the_palette_colon: "a TAB immediately after the palette colon" => "palette:\t# c";
        rejects_no_sp_after_the_colon: "no SP after the colon" => "name:\"x\"";
        rejects_a_sequence: "a sequence" => "- x";
        rejects_an_explicit_key: "an explicit key" => "? x";
        rejects_a_yaml_directive: "a YAML directive" => "%YAML 1.2";
        rejects_a_root_scalar: "a root scalar" => "scalar";
        rejects_a_digit_first_key: "a digit-first key" => "1name: x";
        rejects_a_hyphen_first_key: "a hyphen-first key" => "-name: x";
        rejects_an_underscore_first_key: "an underscore-first key" => "_name: x";
        rejects_a_non_ascii_key: "a non-ASCII key" => "nämé: x";
        rejects_a_key_with_punctuation: "a key with punctuation" => "na.me: x";
        rejects_a_bom_before_a_key: "a BOM before a key" => "\u{FEFF}name: x";
        rejects_a_bom_before_a_comment: "a BOM before a comment" => "\u{FEFF}# c";
        rejects_two_leading_boms: "two leading BOMs" => "\u{FEFF}\u{FEFF}name: x";
        rejects_a_1025_character_key: "a 1025-character key" => &format!("{}: x", "a".repeat(1025));
    }

    #[test]
    fn accepts_a_1024_character_key() {
        accepts(
            "a 1024-character key",
            &before_sample(&format!("{}: x", "a".repeat(1024))),
        );
    }

    #[test]
    fn accepts_case_distinct_top_level_keys() {
        accepts(
            "case-distinct top-level keys",
            &before_sample("Name: \"Other\""),
        );
    }

    #[test]
    fn accepts_ascii_key_separators() {
        accepts("ASCII key separators", &before_sample("Extra_2-key: x"));
    }

    fn reserved_spellings() -> impl Iterator<Item = String> {
        [
            "null", "true", "false", "yes", "no", "on", "off", "y", "n", "inf", "nan", "infinity",
        ]
        .into_iter()
        .flat_map(|word| [word.to_owned(), word.to_ascii_uppercase()])
    }

    #[test]
    fn rejects_reserved_key_spelling() {
        for spelling in reserved_spellings() {
            rejects(
                &format!("reserved key {spelling}"),
                &before_sample(&format!("{spelling}: x")),
                KeyForm,
                1,
            );
        }
    }

    #[test]
    fn rejects_reserved_plain_value_spelling() {
        for spelling in reserved_spellings() {
            rejects(
                &format!("reserved plain value {spelling}"),
                &named(&spelling),
                ValueForm,
                2,
            );
        }
    }

    // In the JDK 25.0.2 root locale, U+212A (Kelvin sign) is the only non-ASCII code point whose
    // lowercase is pure ASCII (`k`), and no reserved word holds a `k`. So Kotlin keeps these as plain
    // values, and `\u{130}nf` lowercases to `i\u{307}nf`, not `inf`.
    #[test]
    fn reserved_words_ignore_non_ascii_lookalikes() {
        for value in ["nul\u{212A}", "o\u{212A}", "n\u{17F}"] {
            accepts(value, &named(value));
        }
        for value in ["nul\u{212A}", "n\u{17F}", "\u{130}nf"] {
            assert!(!TintedSchemes::is_reserved(value), "{value}");
        }
        assert!(TintedSchemes::is_reserved("InFiNiTy"));
    }

    #[test]
    fn rejects_a_repeated_known_key_before_its_malformed_value() {
        rejects(
            "a repeated known key before its malformed value",
            &before_sample("name: x\nname: 'bad'"),
            DuplicateKey,
            2,
        );
    }

    #[test]
    fn rejects_a_repeated_unknown_key() {
        rejects(
            "a repeated unknown key",
            &before_sample("extra: x\nextra: y"),
            DuplicateKey,
            2,
        );
    }

    #[test]
    fn rejects_a_repeated_palette_header() {
        rejects(
            "a repeated palette header",
            &format!("{}palette: {{}}", sample()),
            DuplicateKey,
            21,
        );
    }

    rejects_each! { named, ValueForm, 2;
        rejects_single_quotes: "single quotes" => "'Paper'";
        rejects_an_escape: "an escape" => "\"a\\nb\"";
        rejects_an_unterminated_quote: "an unterminated quote" => "\"Paper";
        rejects_text_after_a_quote: "text after a quote" => "\"Paper\"x";
        rejects_an_adjacent_quoted_comment: "an adjacent quoted comment" => "\"Paper\"# c";
        rejects_a_flow_sequence: "a flow sequence" => "[a, b]";
        rejects_a_flow_mapping: "a flow mapping" => "{a: b}";
        rejects_an_anchor: "an anchor" => "&a Paper";
        rejects_an_alias: "an alias" => "*a";
        rejects_a_tag: "a tag" => "!!str Paper";
        rejects_a_folded_block: "a folded block" => ">\n  Paper";
        rejects_a_literal_strip_indicator: "a literal strip indicator" => "|-\n  Paper";
        rejects_a_literal_keep_indicator: "a literal keep indicator" => "|+\n  Paper";
        rejects_a_literal_trailing_comment: "a literal trailing comment" => "| # c\n  Paper";
        rejects_a_literal_trailing_sp: "a literal trailing SP" => "| \n  Paper";
        rejects_an_internal_hash_in_plain: "an internal hash in PLAIN" => "Pa#per";
        rejects_an_internal_tab_in_plain: "an internal TAB in PLAIN" => "Pa\tper";
        rejects_a_colon_followed_by_sp_in_plain: "a colon followed by SP in PLAIN" => "Paper: theme";
        rejects_a_terminal_colon_in_plain: "a terminal colon in PLAIN" => "Paper :  ";
        rejects_a_non_ascii_initial_plain_letter: "a non-ASCII initial PLAIN letter" => "éclair";
        rejects_a_numeric_plain_value: "a numeric PLAIN value" => "123";
        rejects_a_non_breaking_space_before_a_comment: "a non-breaking-space before a comment" => "\"Paper\"\u{A0}# c";
    }

    #[test]
    fn rejects_an_empty_top_level_value_shape_index() {
        for (index, value) in ["", " ", "#x", "\t", "\t# c"].iter().enumerate() {
            rejects(
                &format!("an empty top-level value shape {index}"),
                &named(value),
                EmptyValue,
                2,
            );
        }
    }

    #[test]
    fn rejects_a_top_level_colon_followed_immediately_by_eol() {
        rejects(
            "a top-level colon followed immediately by EOL",
            &sample().replacen("name: \"Paper\"", "name:", 1),
            EmptyValue,
            2,
        );
    }

    #[test]
    fn rejects_a_literal_block_for_key() {
        for key in ["system", "variant", "slug"] {
            rejects(
                &format!("a literal block for {key}"),
                &before_sample(&format!("{key}: |\n  value")),
                ValueForm,
                1,
            );
        }
    }

    accepts_each! { named;
        accepts_a_quoted_sp_trailer: "a quoted SP trailer" => "\"Paper\"  ";
        accepts_a_quoted_tab_trailer: "a quoted TAB trailer" => "\"Paper\"\t";
        accepts_a_quoted_comment: "a quoted comment" => "\"Paper\" \t# c";
        accepts_an_empty_quoted_value: "an empty quoted value" => "\"\"";
        accepts_a_plain_value: "a PLAIN value" => "Paper";
        accepts_a_plain_comment: "a PLAIN comment" => "Paper # c";
        accepts_a_plain_tab_trailer: "a PLAIN TAB trailer" => "Paper\t";
        accepts_a_plain_sp_tab_trailer: "a PLAIN SP TAB trailer" => "Paper \t";
        accepts_a_plain_tab_comment_trailer: "a PLAIN TAB comment trailer" => "Paper \t# c";
        accepts_an_embedded_plain_quote: "an embedded PLAIN quote" => "Pa\"per";
        accepts_a_plain_colon_without_following_sp: "a PLAIN colon without following SP" => "a :b";
    }

    #[test]
    fn accepts_a_trimmed_system_tab_trailer() {
        accepts(
            "a trimmed system TAB trailer",
            &sample().replacen("system: \"base16\"", "system: base16\t", 1),
        );
    }

    #[test]
    fn accepts_a_trimmed_system_sp_tab_trailer() {
        accepts(
            "a trimmed system SP TAB trailer",
            &sample().replacen("system: \"base16\"", "system: base16 \t", 1),
        );
    }

    #[test]
    fn accepts_multiple_sp_after_a_top_level_colon() {
        accepts(
            "multiple SP after a top-level colon",
            &named("   \"Paper\""),
        );
    }

    #[test]
    fn accepts_palette_header_trailer_shape_index() {
        for (index, suffix) in ["", " ", " # c", " \t# c", " \t"].iter().enumerate() {
            accepts(
                &format!("palette header trailer shape {index}"),
                &sample().replacen("palette:", &format!("palette:{suffix}"), 1),
            );
        }
    }

    #[test]
    fn rejects_a_palette_flow_mapping() {
        rejects_as(
            "a palette flow mapping",
            &sample().replacen("palette:", "palette: {}", 1),
            PaletteValueForm,
            4,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_a_label_palette_value() {
        let cases = [
            ("empty", ""),
            ("comment", "#abcdef"),
            ("plain", "abcdef"),
            ("single-quoted", "'#abcdef'"),
            ("anchor", "&a \"#abcdef\""),
            ("alias", "*a"),
            ("unterminated", "\"#abcdef"),
            ("adjacent-comment", "\"#abcdef\"# c"),
            ("trailing-text", "\"#abcdef\"x"),
            ("escaped", "\"#abc\\ndef\""),
        ];
        for (label, value) in cases {
            rejects_as(
                &format!("a {label} palette value"),
                &palette_entry(value),
                PaletteValueForm,
                5,
                TintedFailureKind::SchemePalette,
            );
        }
    }

    #[test]
    fn rejects_a_palette_entry_colon_followed_immediately_by_eol() {
        rejects_as(
            "a palette entry colon followed immediately by EOL",
            &sample().replacen("  base00: \"#abcdef\"", "  base00:", 1),
            PaletteValueForm,
            5,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_label_in_a_palette_prefix() {
        let cases = [
            ("four SP", "    base00: \"#abcdef\""),
            ("one SP", " base00: \"#abcdef\""),
            ("TAB after the colon", "  base00:\t\"#abcdef\""),
            ("SP before the colon", "  base00 : \"#abcdef\""),
            ("a key punctuation", "  base.00: \"#abcdef\""),
            ("no SP after the colon", "  base00:\"#abcdef\""),
        ];
        for (label, entry) in cases {
            rejects(
                &format!("{label} in a palette prefix"),
                &sample().replacen("  base00: \"#abcdef\"", entry, 1),
                Indentation,
                5,
            );
        }
    }

    #[test]
    fn accepts_several_sp_after_a_palette_entry_colon() {
        accepts(
            "several SP after a palette entry colon",
            &palette_entry("   \"#abcdef\""),
        );
    }

    #[test]
    fn accepts_a_palette_value_trailer() {
        accepts(
            "a palette value trailer",
            &palette_entry("\"#abcdef\" \t# c"),
        );
    }

    #[test]
    fn rejects_a_repeated_palette_key_before_its_malformed_value() {
        rejects(
            "a repeated palette key before its malformed value",
            &sample().replacen("  base01: \"#abcdef\"", "  base00: 'bad'", 1),
            DuplicateKey,
            6,
        );
    }

    accepts_each! { then_sample;
        accepts_a_literal_description: "a literal description" => "description: |\n  one\n  two\n";
        accepts_a_literal_unknown_key: "a literal unknown key" => "extra: |\n one\n  two\n";
        accepts_an_indented_hash_as_literal_content: "an indented hash as literal content" => "description: |\n  # content\n  two\n";
        accepts_tab_inside_literal_content: "TAB inside literal content" => "description: |\n  \tcontent\n  two\n";
        accepts_a_less_indented_trailing_comment: "a less-indented trailing comment" => "description: |\n    one\n  # c\n";
    }

    #[test]
    fn accepts_literal_content_ending_at_eof() {
        accepts(
            "literal content ending at EOF",
            &format!("{}description: |\n  content", sample()),
        );
    }

    #[test]
    fn rejects_a_literal_block_with_label() {
        let cases = [
            ("no next line", "description: |"),
            ("a final line ending", "description: |\n"),
            ("an immediate empty line", "description: |\n\n"),
            ("an immediate SP-only line", "description: |\n  \n"),
            ("an immediate TAB-only line", "description: |\n \t\n"),
            ("an unindented next line", "description: |\ncontent\n"),
            ("a column-zero comment", "description: |\n# c\n"),
        ];
        for (label, text) in cases {
            rejects(&format!("a literal block with {label}"), text, ValueForm, 1);
        }
    }

    #[test]
    fn rejects_literal_content_after_a_blank_line() {
        rejects(
            "literal content after a blank line",
            &before_sample("description: |\n  one\n\n  two"),
            Indentation,
            4,
        );
    }

    #[test]
    fn rejects_literal_content_after_a_less_indented_comment() {
        rejects(
            "literal content after a less-indented comment",
            &before_sample("description: |\n    one\n  # c\n    two"),
            Indentation,
            4,
        );
    }

    #[test]
    fn rejects_less_indented_literal_text() {
        rejects(
            "less-indented literal text",
            &before_sample("description: |\n    one\n  two"),
            Indentation,
            3,
        );
    }

    #[test]
    fn rejects_an_unrelated_indented_line() {
        rejects(
            "an unrelated indented line",
            &before_sample("  stray"),
            Indentation,
            1,
        );
    }

    #[test]
    fn rejects_an_indented_plain_continuation() {
        rejects(
            "an indented PLAIN continuation",
            &named("Paper\n  continued"),
            Indentation,
            3,
        );
    }

    #[test]
    fn rejects_entries_under_an_empty_unknown_key() {
        rejects(
            "entries under an empty unknown key",
            &before_sample("extra:\n  nested: x"),
            EmptyValue,
            1,
        );
    }

    #[test]
    fn renders_system_in_the_selected_mode_scope_without_a_declared_variant() {
        for mode in ThemeMode::ENTRIES {
            for (system, text) in [("Base16", sample()), ("Base24", base24())] {
                let css = stylesheet(&text, mode);
                assert!(
                    has_shape(&css, mode),
                    "renders {system} in the selected {mode:?} scope: {css}"
                );
            }
        }
    }

    #[test]
    fn hostile_and_benign_metadata_render_identical_bytes_in_mode() {
        for mode in ThemeMode::ENTRIES {
            assert_eq!(
                stylesheet(&twin(PAYLOAD), mode).into_bytes(),
                stylesheet(&twin("Paper"), mode).into_bytes(),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn hostile_metadata_is_absent_from_the_rendered_mode_stylesheet() {
        for mode in ThemeMode::ENTRIES {
            let css = stylesheet(&twin(PAYLOAD), mode);
            for marker in ["PBHOSTILE", "</style>", "url(", "*/", "@import"] {
                assert!(!css.contains(marker), "{marker} in {mode:?}");
            }
        }
    }

    /// A scheme whose every slot has its own color: `baseXY` holds `#XYXYXY`.
    fn distinct(system: &str, slots: &[&str]) -> String {
        let mut text =
            format!("system: \"{system}\"\nname: \"Distinct\"\nauthor: \"Author\"\npalette:\n");
        for slot in slots {
            let digits = &slot[4..];
            text.push_str(&format!("  {slot}: \"#{digits}{digits}{digits}\"\n"));
        }
        text
    }

    // The exact output, so the mapping table, its Base24 slots and its Base16 fallbacks are pinned
    // byte for byte. The compiled Kotlin converter produced the same bytes for both documents.
    #[test]
    fn renders_exact_declarations_for_distinct_slot_colors() {
        let base24_body = "  --pb-theme-background: #000000;\n  --pb-theme-foreground: #050505;\n  \
            --pb-theme-primary: #0d0d0d;\n  --pb-theme-primary-foreground: #000000;\n  \
            --pb-theme-muted: #010101;\n  --pb-theme-muted-foreground: #040404;\n  --pb-theme-ring: #161616;\n  \
            --pb-theme-selection: #020202;\n  --pb-theme-selection-foreground: #050505;\n  \
            --pb-theme-destructive: #121212;\n  --pb-theme-warning: #131313;\n  --pb-theme-success: #141414;\n  \
            --pb-theme-syntax-keyword: #171717;\n  --pb-theme-syntax-string: #141414;\n  \
            --pb-theme-syntax-comment: #040404;\n  --pb-theme-syntax-literal: #090909;\n  \
            --pb-theme-syntax-title: #161616;\n  --pb-theme-syntax-attribute: #121212;\n";
        let base16_body = "  --pb-theme-background: #000000;\n  --pb-theme-foreground: #050505;\n  \
            --pb-theme-primary: #0d0d0d;\n  --pb-theme-primary-foreground: #000000;\n  \
            --pb-theme-muted: #010101;\n  --pb-theme-muted-foreground: #040404;\n  --pb-theme-ring: #0d0d0d;\n  \
            --pb-theme-selection: #020202;\n  --pb-theme-selection-foreground: #050505;\n  \
            --pb-theme-destructive: #080808;\n  --pb-theme-warning: #0a0a0a;\n  --pb-theme-success: #0b0b0b;\n  \
            --pb-theme-syntax-keyword: #0e0e0e;\n  --pb-theme-syntax-string: #0b0b0b;\n  \
            --pb-theme-syntax-comment: #040404;\n  --pb-theme-syntax-literal: #090909;\n  \
            --pb-theme-syntax-title: #0d0d0d;\n  --pb-theme-syntax-attribute: #080808;\n";
        let slots = TintedSchemes::BASE24_SLOTS;
        for (text, body) in [
            (distinct("base24", &slots), base24_body),
            (distinct("base16", &slots[..16]), base16_body),
        ] {
            assert_eq!(
                stylesheet(&text, Light),
                format!(":where(:root:not([data-theme=\"dark\"])) {{\n{body}}}\n")
            );
            assert_eq!(
                stylesheet(&text, Dark),
                format!(":where(:root[data-theme=\"dark\"]) {{\n{body}}}\n")
            );
        }
    }

    // The converter half of `LocalThemeStylesheetsNativeTest.themesDirectorySchemeWithNonAsciiAuthorConverts`,
    // with its scheme text and expected CSS (`trimIndent()` applied by hand). The adapter half, which reads
    // the file and strips the BOM, waits for the filesystem adapter's port.
    #[test]
    fn themes_directory_scheme_with_non_ascii_author_converts() {
        let mut scheme = String::from(
            "system: \"base24\"\r\nname: \"Paper\"\r\nauthor: \"Jos\u{e9} \u{65e5}\u{672c}\"\r\npalette:\r\n",
        );
        for slot in "0123456789ABCDEF".chars() {
            scheme.push_str(&format!("  base0{slot}: \"#AABBCC\"\r\n"));
        }
        for slot in '0'..='7' {
            scheme.push_str(&format!("  base1{slot}: \"#DDEEFF\"\r\n"));
        }
        let expected_scheme_css = ":where(:root:not([data-theme=\"dark\"])) {\n\
            \x20 --pb-theme-background: #aabbcc;\n\
            \x20 --pb-theme-foreground: #aabbcc;\n\
            \x20 --pb-theme-primary: #aabbcc;\n\
            \x20 --pb-theme-primary-foreground: #aabbcc;\n\
            \x20 --pb-theme-muted: #aabbcc;\n\
            \x20 --pb-theme-muted-foreground: #aabbcc;\n\
            \x20 --pb-theme-ring: #ddeeff;\n\
            \x20 --pb-theme-selection: #aabbcc;\n\
            \x20 --pb-theme-selection-foreground: #aabbcc;\n\
            \x20 --pb-theme-destructive: #ddeeff;\n\
            \x20 --pb-theme-warning: #ddeeff;\n\
            \x20 --pb-theme-success: #ddeeff;\n\
            \x20 --pb-theme-syntax-keyword: #ddeeff;\n\
            \x20 --pb-theme-syntax-string: #ddeeff;\n\
            \x20 --pb-theme-syntax-comment: #aabbcc;\n\
            \x20 --pb-theme-syntax-literal: #aabbcc;\n\
            \x20 --pb-theme-syntax-title: #ddeeff;\n\
            \x20 --pb-theme-syntax-attribute: #ddeeff;\n\
            }\n";
        assert_eq!(stylesheet(&scheme, Light), expected_scheme_css);
    }

    #[test]
    fn rejects_a_missing_key() {
        let keys = [
            ("system", SystemMissing, TintedFailureKind::SchemeSystem),
            ("name", RequiredKeyMissing, TintedFailureKind::SchemeSyntax),
            (
                "author",
                RequiredKeyMissing,
                TintedFailureKind::SchemeSyntax,
            ),
            ("palette", PaletteMissing, TintedFailureKind::SchemePalette),
        ];
        for (key, rule, kind) in keys {
            rejects_as(
                &format!("a missing {key}"),
                &without_key(key),
                rule,
                None,
                kind,
            );
        }
    }

    #[test]
    fn rejects_an_entirely_absent_document() {
        rejects_as(
            "an entirely absent document",
            "",
            SystemMissing,
            None,
            TintedFailureKind::SchemeSystem,
        );
    }

    #[test]
    fn rejects_a_missing_palette_before_an_unsupported_system() {
        rejects_as(
            "a missing palette before an unsupported system",
            &without_key("palette").replacen("base16", "other", 1),
            PaletteMissing,
            None,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_a_missing_author_before_an_unsupported_variant() {
        rejects(
            "a missing author before an unsupported variant",
            &format!("variant: Other\n{}", without_key("author")),
            RequiredKeyMissing,
            None,
        );
    }

    #[test]
    fn accepts_the_system_system_as_plain() {
        for (system, text) in [("base16", sample()), ("base24", base24())] {
            accepts(
                &format!("the {system} system as PLAIN"),
                &text.replacen(
                    &format!("system: \"{system}\""),
                    &format!("system: {system}"),
                    1,
                ),
            );
        }
    }

    #[test]
    fn accepts_the_system_system_as_dq() {
        for (system, text) in [("base16", sample()), ("base24", base24())] {
            accepts(&format!("the {system} system as DQ"), &text);
        }
    }

    #[test]
    fn rejects_unsupported_system_token_as_form() {
        for token in ["Base16", "BASE16", "tinted8", "other"] {
            for (form, value) in [("PLAIN", token.to_owned()), ("DQ", format!("\"{token}\""))] {
                rejects_as(
                    &format!("unsupported system {token} as {form}"),
                    &sample().replacen("system: \"base16\"", &format!("system: {value}"), 1),
                    SystemUnsupported,
                    1,
                    TintedFailureKind::SchemeSystem,
                );
            }
        }
    }

    #[test]
    fn rejects_unsupported_quoted_system_content_index() {
        for (index, token) in ["", " base16", "base16 ", "Error: Unable to create file"]
            .iter()
            .enumerate()
        {
            rejects_as(
                &format!("unsupported quoted system content {index}"),
                &sample().replacen("system: \"base16\"", &format!("system: \"{token}\""), 1),
                SystemUnsupported,
                1,
                TintedFailureKind::SchemeSystem,
            );
        }
    }

    #[test]
    fn rejects_a_non_breaking_space_retained_in_a_plain_system() {
        rejects_as(
            "a non-breaking space retained in a PLAIN system",
            &sample().replacen("system: \"base16\"", "system: base16\u{A0}", 1),
            SystemUnsupported,
            1,
            TintedFailureKind::SchemeSystem,
        );
    }

    #[test]
    fn rejects_unsupported_variant_token_as_form() {
        for token in ["Dark", "LIGHT", "other"] {
            for (form, value) in [("PLAIN", token.to_owned()), ("DQ", format!("\"{token}\""))] {
                rejects_as(
                    &format!("unsupported variant {token} as {form}"),
                    &before_sample(&format!("variant: {value}")),
                    VariantUnsupported,
                    1,
                    TintedFailureKind::SchemeVariant,
                );
            }
        }
    }

    #[test]
    fn rejects_unsupported_quoted_variant_content_index() {
        for (index, token) in ["", " dark", "dark ", "Error: Unable to create file"]
            .iter()
            .enumerate()
        {
            rejects_as(
                &format!("unsupported quoted variant content {index}"),
                &before_sample(&format!("variant: \"{token}\"")),
                VariantUnsupported,
                1,
                TintedFailureKind::SchemeVariant,
            );
        }
    }

    #[test]
    fn rejects_a_bom_retained_in_a_plain_variant() {
        rejects_as(
            "a BOM retained in a PLAIN variant",
            &before_sample("variant: dark\u{FEFF}"),
            VariantUnsupported,
            1,
            TintedFailureKind::SchemeVariant,
        );
    }

    #[test]
    fn accepts_a_canonical_quoted_slug_slug() {
        for slug in ["paper", "my-theme-2", "123", "0-a"] {
            accepts(
                &format!("a canonical quoted slug {slug}"),
                &before_sample(&format!("slug: \"{slug}\"")),
            );
        }
    }

    #[test]
    fn accepts_a_canonical_plain_slug_slug() {
        for slug in ["paper", "my-theme-2"] {
            accepts(
                &format!("a canonical PLAIN slug {slug}"),
                &before_sample(&format!("slug: {slug}")),
            );
        }
    }

    #[test]
    fn rejects_a_malformed_quoted_slug_index() {
        let slugs = [
            "a/b", "", "My_Theme", "UPPER", "a b", "a.b", "..", "éclair", "-a", "a-", "a--b",
        ];
        for (index, slug) in slugs.iter().enumerate() {
            rejects(
                &format!("a malformed quoted slug {index}"),
                &before_sample(&format!("slug: \"{slug}\"")),
                SlugForm,
                1,
            );
        }
    }

    #[test]
    fn rejects_a_malformed_plain_slug_index() {
        for (index, slug) in ["a/b", "My_Theme", "a b", "a.b", "a--b"].iter().enumerate() {
            rejects(
                &format!("a malformed PLAIN slug {index}"),
                &before_sample(&format!("slug: {slug}")),
                SlugForm,
                1,
            );
        }
    }

    #[test]
    fn rejects_known_system_validation_before_variant_and_slug_in_file_order() {
        rejects_as(
            "known system validation before variant and slug in file order",
            &format!(
                "slug: \"a/b\"\nvariant: Other\n{}",
                sample().replacen("base16", "other", 1)
            ),
            SystemUnsupported,
            3,
            TintedFailureKind::SchemeSystem,
        );
    }

    #[test]
    fn rejects_known_variant_validation_before_an_earlier_slug() {
        rejects_as(
            "known variant validation before an earlier slug",
            &before_sample("slug: \"a/b\"\nvariant: Other"),
            VariantUnsupported,
            2,
            TintedFailureKind::SchemeVariant,
        );
    }

    #[test]
    fn rejects_slug_validation_before_palette_colors() {
        rejects(
            "slug validation before palette colors",
            &format!("slug: \"a/b\"\n{}", palette_entry("\"badhex\"")),
            SlugForm,
            1,
        );
    }

    #[test]
    fn rejects_a_palette_key_named_like_a_top_level_key_before_its_missing_slot() {
        rejects_as(
            "a palette key named like a top-level key before its missing slot",
            &extra_before_missing(),
            SlotUnexpected,
            5,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn accepts_a_top_level_key_named_like_a_palette_slot() {
        accepts(
            "a top-level key named like a palette slot",
            &before_sample("base00: spare"),
        );
    }

    #[test]
    fn rejects_the_first_extra_palette_key_in_file_order() {
        rejects_as(
            "the first extra palette key in file order",
            &sample().replacen(
                "  base00: \"#abcdef\"",
                "  zebra: \"#abcdef\"\n  alpha: \"#abcdef\"",
                1,
            ),
            SlotUnexpected,
            5,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_lowercase_slot_letters_as_unexpected_keys() {
        rejects_as(
            "lowercase slot letters as unexpected keys",
            &sample().replacen("  base0A:", "  base0a:", 1),
            SlotUnexpected,
            15,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_uppercase_slot_prefixes_as_unexpected_keys() {
        rejects_as(
            "uppercase slot prefixes as unexpected keys",
            &sample().replacen("  base00:", "  BASE00:", 1),
            SlotUnexpected,
            5,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_an_extended_slot_in_a_base16_palette() {
        rejects_as(
            "an extended slot in a Base16 palette",
            &format!("{}  base12: \"#abcdef\"\n", sample()),
            SlotUnexpected,
            21,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_a_missing_label() {
        let sample = sample();
        let base24 = base24();
        // Kotlin `substringBefore("  base00:")`.
        let every = sample
            .split_once("  base00:")
            .map_or(sample.as_str(), |(before, _)| before)
            .to_owned();
        let cases = [
            (
                "the first Base16 slot",
                sample.replacen("  base00: \"#abcdef\"\n", "", 1),
            ),
            (
                "the last Base16 slot",
                sample.replacen("  base0F: \"#abcdef\"\n", "", 1),
            ),
            ("every Base16 slot", every),
            (
                "the last Base24 slot",
                base24.replacen("  base17: \"#abcdef\"\n", "", 1),
            ),
            (
                "a Base24 slot in the basic set",
                base24.replacen("  base0A: \"#abcdef\"\n", "", 1),
            ),
            (
                "the extended set in a Base24 palette",
                sample.replacen("base16", "base24", 1),
            ),
        ];
        for (label, text) in cases {
            rejects_as(
                &format!("a missing {label}"),
                &text,
                SlotMissing,
                4,
                TintedFailureKind::SchemePalette,
            );
        }
    }

    #[test]
    fn rejects_extra_slot_validation_before_an_earlier_invalid_color() {
        rejects_as(
            "extra slot validation before an earlier invalid color",
            &format!("{}  extra: \"#abcdef\"\n", palette_entry("\"badhex\"")),
            SlotUnexpected,
            21,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_missing_slot_validation_before_an_earlier_invalid_color() {
        rejects_as(
            "missing slot validation before an earlier invalid color",
            &palette_entry("\"badhex\"").replacen("  base0F: \"#abcdef\"\n", "", 1),
            SlotMissing,
            4,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_noncanonical_hex_spelling_index() {
        for (index, hex) in ["abcdef", "ABCDEF", "123456", "abc", "#abc", "#A0b"]
            .iter()
            .enumerate()
        {
            rejects_as(
                &format!("noncanonical hex spelling {index}"),
                &palette_entry(&format!("\"{hex}\"")),
                HexSpelling,
                5,
                TintedFailureKind::SchemePalette,
            );
        }
    }

    #[test]
    fn rejects_invalid_hex_with_label() {
        let cases = [
            ("eight digits", "#12345678"),
            ("double hash", "##abcdef"),
            ("non-ASCII lookalike", "#abｃdef"),
            ("empty", ""),
            ("hash only", "#"),
            ("one digit", "#1"),
            ("two digits", "#12"),
            ("four digits", "#1234"),
            ("five digits", "#12345"),
            ("seven digits", "#1234567"),
            ("four bare digits", "1234"),
            ("five bare digits", "12345"),
            ("seven bare digits", "1234567"),
            ("leading padding", " #abcdef"),
            ("trailing padding", "#abcdef "),
            ("space after hash", "# abcdef"),
            ("0x prefix", "0xabcdef"),
            ("nonhex characters", "#abcdeg"),
            ("internal TAB", "#ab\tcde"),
        ];
        for (label, hex) in cases {
            rejects_as(
                &format!("invalid hex with {label}"),
                &palette_entry(&format!("\"{hex}\"")),
                HexInvalid,
                5,
                TintedFailureKind::SchemePalette,
            );
        }
    }

    #[test]
    fn accepts_mixed_case_six_digit_slot_hex() {
        for mode in ThemeMode::ENTRIES {
            let css = stylesheet(&palette_entry("\"#e0f0eF\""), mode);
            assert!(
                css.contains("  --pb-theme-background: #e0f0ef;\n"),
                "{mode:?}"
            );
            assert!(
                css.contains("  --pb-theme-primary-foreground: #e0f0ef;\n"),
                "{mode:?}"
            );
            assert!(!css.contains("#e0f0eF"), "{mode:?}");
        }
    }

    #[test]
    fn renders_uppercase_base24_source_hex_as_exact_lowercase_values() {
        for mode in ThemeMode::ENTRIES {
            let css = stylesheet(&base24().replace("#abcdef", "#ABCDEF"), mode);
            assert!(
                css.contains("  --pb-theme-background: #abcdef;\n"),
                "{mode:?}"
            );
            assert!(css.contains("  --pb-theme-ring: #abcdef;\n"), "{mode:?}");
            assert!(!css.contains("#ABCDEF"), "{mode:?}");
        }
    }

    #[test]
    fn rejects_invalid_hex_at_its_own_later_entry() {
        rejects_as(
            "invalid hex at its own later entry",
            &sample().replacen("  base0F: \"#abcdef\"", "  base0F: \"#abcdeg\"", 1),
            HexInvalid,
            20,
            TintedFailureKind::SchemePalette,
        );
    }

    /// Kotlin's `variant to mode` pairs, each with its two spellings and the other mode.
    fn declared_variants()
    -> impl Iterator<Item = (&'static str, ThemeMode, ThemeMode, &'static str, String)> {
        [("light", Light, Dark), ("dark", Dark, Light)]
            .into_iter()
            .flat_map(|(variant, mode, other)| {
                [
                    ("PLAIN", variant.to_owned()),
                    ("DQ", format!("\"{variant}\"")),
                ]
                .map(|(form, value)| {
                    (
                        variant,
                        mode,
                        other,
                        form,
                        format!("variant: {value}\n{}", sample()),
                    )
                })
            })
    }

    #[test]
    fn accepts_matching_variant_variant_as_form() {
        for (variant, mode, _, form, text) in declared_variants() {
            accepts_in(
                &format!("matching {variant} variant as {form}"),
                &text,
                &[mode],
            );
        }
    }

    #[test]
    fn rejects_a_variant_variant_selected_as_other_in_form() {
        for (variant, _, other, form, text) in declared_variants() {
            rejects_in(
                &format!("a {variant} variant selected as {} in {form}", other.name()),
                &text,
                VariantMismatch,
                Some(1),
                TintedFailureKind::VariantMismatch,
                &[other],
            );
        }
    }

    #[test]
    fn accepts_no_declared_variant_in_either_mode() {
        accepts("no declared variant in either mode", &sample());
    }

    #[test]
    fn accepts_no_declared_variant_in_a_base24_scheme() {
        accepts("no declared variant in a Base24 scheme", &base24());
    }

    #[test]
    fn accepts_plain_values_in_a_yml_shaped_scheme() {
        accepts(
            "PLAIN values in a yml-shaped scheme",
            &sample()
                .replacen("system: \"base16\"", "system: base16", 1)
                .replacen("name: \"Paper\"", "name: Paper", 1),
        );
    }

    #[test]
    fn rejects_a_character_defect_before_mode_comparison() {
        rejects(
            "a character defect before mode comparison",
            &format!("variant: light\n{}# \u{0}", sample()),
            ControlCharacter,
            22,
        );
    }

    #[test]
    fn rejects_a_line_defect_before_mode_comparison() {
        rejects(
            "a line defect before mode comparison",
            &before_sample("variant: light\n? invalid"),
            KeyForm,
            2,
        );
    }

    #[test]
    fn rejects_a_missing_required_field_before_mode_comparison() {
        rejects(
            "a missing required field before mode comparison",
            &format!("variant: light\n{}", without_key("author")),
            RequiredKeyMissing,
            None,
        );
    }

    #[test]
    fn rejects_an_unsupported_system_before_mode_comparison() {
        rejects_as(
            "an unsupported system before mode comparison",
            &format!(
                "variant: light\n{}",
                sample().replacen("base16", "other", 1)
            ),
            SystemUnsupported,
            2,
            TintedFailureKind::SchemeSystem,
        );
    }

    #[test]
    fn rejects_an_extra_palette_key_before_mode_comparison() {
        rejects_as(
            "an extra palette key before mode comparison",
            &format!("variant: light\n{}", extra_before_missing()),
            SlotUnexpected,
            6,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_a_missing_slot_before_mode_comparison() {
        rejects_as(
            "a missing slot before mode comparison",
            &format!(
                "variant: light\n{}",
                sample().replacen("  base0F: \"#abcdef\"\n", "", 1)
            ),
            SlotMissing,
            5,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_a_noncanonical_hex_spelling_before_mode_comparison() {
        rejects_as(
            "a noncanonical hex spelling before mode comparison",
            &format!("variant: light\n{}", palette_entry("\"abc\"")),
            HexSpelling,
            6,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn rejects_an_invalid_hex_before_mode_comparison() {
        rejects_as(
            "an invalid hex before mode comparison",
            &format!("variant: light\n{}", palette_entry("\"badhex\"")),
            HexInvalid,
            6,
            TintedFailureKind::SchemePalette,
        );
    }

    #[test]
    fn accepts_the_measured_crlf_hand_text_without_a_variant() {
        let cases = oracle::resource("scheme-oracle-cases.json");
        let matching: Vec<_> = cases
            .get("hand")
            .array()
            .iter()
            .filter(|case| case.string("id") == "crlf")
            .collect();
        let [crlf] = matching[..] else {
            panic!(
                "expected exactly one crlf hand case, found {}",
                matching.len()
            );
        };
        accepts(
            "the measured CRLF hand text without a variant",
            &crlf.string("text").replace("variant: \"dark\"\r\n", ""),
        );
    }

    // The character check keeps line terminators out of every line, so `convert` cannot reach the
    // Java `.` and `$` edges. These pin the matchers directly; each expected value was recorded from
    // `java.util.regex` on JDK 25.0.2.
    #[test]
    fn matchers_follow_java_regex_semantics() {
        for line in [
            "name:\n",
            "name:\r\n",
            "name:\r",
            "name:\u{85}",
            "name:\u{2028}",
            "name:\u{2029}",
            "name: x",
            "name:",
        ] {
            assert_eq!(TintedSchemes::top_entry(line), Some("name"), "{line:?}");
        }
        for line in ["name:\n\n", "name:\nx", "name:x", "1a: x", "name :x"] {
            assert_eq!(TintedSchemes::top_entry(line), None, "{line:?}");
        }
        let longest = "a".repeat(1024) + ":";
        assert_eq!(TintedSchemes::top_entry(&longest), Some(&longest[..1024]));
        assert_eq!(TintedSchemes::top_entry(&("a".repeat(1025) + ":")), None);
        assert_eq!(TintedSchemes::top_entry("a-_9: x"), Some("a-_9"));

        for line in ["  base00:\n", "  base00:\r\n", "  base00: x"] {
            assert_eq!(
                TintedSchemes::palette_entry(line),
                Some("base00"),
                "{line:?}"
            );
        }
        for line in ["   base00: x", "  :x", "  b.c: x", "  base00:\t"] {
            assert_eq!(TintedSchemes::palette_entry(line), None, "{line:?}");
        }

        for (text, expected) in [
            ("\"a\nb\"", Some("a\nb")),
            ("\"a\" #x\u{85}", None),
            ("\"a\" #x", Some("a")),
            ("\"a\"\t#", Some("a")),
            ("\"a\"#x", None),
            ("\"a\\\"", None),
            ("\"a\"\"", None),
            ("\"\"", Some("")),
            ("\"a\" \t ", Some("a")),
        ] {
            assert_eq!(TintedSchemes::quoted(text), expected, "{text:?}");
        }
        for (text, expected) in [
            ("", true),
            (" \t ", true),
            (" #a", true),
            ("\t#", true),
            ("#a", false),
            (" #a\u{2028}", false),
            (" #a\r", false),
            (" #a\n", false),
            (" x", false),
        ] {
            assert_eq!(TintedSchemes::is_trail(text), expected, "{text:?}");
        }
        for (text, expected) in [
            ("", true),
            ("\t#x", true),
            ("#a\r", false),
            ("#a\u{85}", false),
            ("  ", true),
            (" x", false),
            ("#", true),
        ] {
            assert_eq!(TintedSchemes::is_empty(text), expected, "{text:?}");
        }
        for (text, expected) in [
            ("#abcdef", true),
            ("#ABCDEF", true),
            ("#abcde", false),
            ("#abcdefa", false),
            ("abcdef", false),
            ("#abcd\u{FF45}f", false),
            ("#ab cdef", false),
        ] {
            assert_eq!(TintedSchemes::is_canonical_hex(text), expected, "{text:?}");
        }
        for (text, expected) in [
            ("abc", true),
            ("#abc", true),
            ("abcdef", true),
            ("#abcdef", true),
            ("##abc", false),
            ("#abcd", false),
            ("ab", false),
            ("#", false),
            ("\u{FF41}bc", false),
        ] {
            assert_eq!(TintedSchemes::is_builder_hex(text), expected, "{text:?}");
        }
    }

    mod oracle {
        use std::collections::BTreeSet;
        use std::fmt::Debug;
        use std::fs;
        use std::path::{Path, PathBuf};

        use indexmap::IndexMap;
        use sha2::{Digest, Sha256};

        use super::super::{ThemeMode, TintedConversion, TintedFailure, TintedRule, TintedSchemes};

        const CORPUS_VARIABLE: &str = "PLAINBASE_TEST_TINTED_CORPUS";
        const NEEDS_CORPUS: &str = "this check needs the pinned Tinted corpus";

        #[derive(Debug, Clone, PartialEq)]
        pub(super) enum Json {
            Null,
            Bool(bool),
            Number(String),
            Str(String),
            Array(Vec<Json>),
            Object(IndexMap<String, Json>),
        }

        impl Json {
            fn object(&self) -> &IndexMap<String, Json> {
                match self {
                    Json::Object(object) => object,
                    other => panic!("not a JSON object: {other:?}"),
                }
            }

            pub(super) fn array(&self) -> &[Json] {
                match self {
                    Json::Array(array) => array,
                    other => panic!("not a JSON array: {other:?}"),
                }
            }

            fn str(&self) -> &str {
                match self {
                    Json::Str(text) => text,
                    other => panic!("not a JSON string: {other:?}"),
                }
            }

            /// Kotlin `jsonPrimitive.contentOrNull`.
            fn str_or_null(&self) -> Option<&str> {
                match self {
                    Json::Null => None,
                    other => Some(other.str()),
                }
            }

            fn int(&self) -> usize {
                match self {
                    Json::Number(text) => text.parse().expect("a JSON integer"),
                    other => panic!("not a JSON number: {other:?}"),
                }
            }

            pub(super) fn get(&self, key: &str) -> &Json {
                self.object()
                    .get(key)
                    .unwrap_or_else(|| panic!("Key {key} is missing in the map."))
            }

            pub(super) fn string(&self, key: &str) -> &str {
                self.get(key).str()
            }

            fn objects(&self, key: &str) -> &[Json] {
                self.get(key).array()
            }

            fn strings(&self) -> Vec<&str> {
                self.array().iter().map(Json::str).collect()
            }

            fn flag(&self, key: &str) -> bool {
                matches!(self.object().get(key), Some(Json::Bool(true)))
            }
        }

        struct JsonReader<'a> {
            text: &'a str,
            at: usize,
        }

        impl JsonReader<'_> {
            fn peek(&self) -> Option<u8> {
                self.text.as_bytes().get(self.at).copied()
            }

            fn skip_space(&mut self) {
                while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
                    self.at += 1;
                }
            }

            fn expect(&mut self, byte: u8) {
                assert_eq!(self.peek(), Some(byte), "JSON at byte {}", self.at);
                self.at += 1;
            }

            fn literal(&mut self, word: &str, value: Json) -> Json {
                assert!(
                    self.text[self.at..].starts_with(word),
                    "JSON at byte {}",
                    self.at
                );
                self.at += word.len();
                value
            }

            fn value(&mut self) -> Json {
                self.skip_space();
                match self.peek().expect("a JSON value") {
                    b'{' => {
                        self.at += 1;
                        let mut object = IndexMap::new();
                        self.skip_space();
                        if self.peek() == Some(b'}') {
                            self.at += 1;
                            return Json::Object(object);
                        }
                        loop {
                            self.skip_space();
                            let key = self.string();
                            self.skip_space();
                            self.expect(b':');
                            let value = self.value();
                            object.insert(key, value);
                            self.skip_space();
                            if self.peek() == Some(b',') {
                                self.at += 1;
                            } else {
                                self.expect(b'}');
                                return Json::Object(object);
                            }
                        }
                    }
                    b'[' => {
                        self.at += 1;
                        let mut array = Vec::new();
                        self.skip_space();
                        if self.peek() == Some(b']') {
                            self.at += 1;
                            return Json::Array(array);
                        }
                        loop {
                            array.push(self.value());
                            self.skip_space();
                            if self.peek() == Some(b',') {
                                self.at += 1;
                            } else {
                                self.expect(b']');
                                return Json::Array(array);
                            }
                        }
                    }
                    b'"' => Json::Str(self.string()),
                    b't' => self.literal("true", Json::Bool(true)),
                    b'f' => self.literal("false", Json::Bool(false)),
                    b'n' => self.literal("null", Json::Null),
                    _ => {
                        let start = self.at;
                        while matches!(
                            self.peek(),
                            Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                        ) {
                            self.at += 1;
                        }
                        assert!(self.at > start, "JSON at byte {start}");
                        Json::Number(self.text[start..self.at].to_owned())
                    }
                }
            }

            fn hex4(&mut self) -> u32 {
                let digits = &self.text[self.at..self.at + 4];
                self.at += 4;
                u32::from_str_radix(digits, 16).expect("four hex digits")
            }

            fn string(&mut self) -> String {
                self.expect(b'"');
                let mut out = String::new();
                loop {
                    let rest = &self.text[self.at..];
                    let end = rest.find(['"', '\\']).expect("a terminated JSON string");
                    out.push_str(&rest[..end]);
                    self.at += end;
                    if self.peek() == Some(b'"') {
                        self.at += 1;
                        return out;
                    }
                    self.at += 1;
                    let escape = self.peek().expect("an escape");
                    self.at += 1;
                    out.push(match escape {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{C}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let unit = self.hex4();
                            let code = if (0xD800..0xDC00).contains(&unit) {
                                self.expect(b'\\');
                                self.expect(b'u');
                                let low = self.hex4();
                                assert!(
                                    (0xDC00..0xE000).contains(&low),
                                    "a lone surrogate in JSON"
                                );
                                0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
                            } else {
                                unit
                            };
                            char::from_u32(code).expect("a lone surrogate in JSON")
                        }
                        other => panic!("bad JSON escape {other}"),
                    });
                }
            }
        }

        /// A resource of the Kotlin test tree, read where it lives.
        pub(super) fn resource(name: &str) -> Json {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../server/src/test/resources/tinted")
                .join(name);
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            let mut reader = JsonReader { text: &text, at: 0 };
            let value = reader.value();
            reader.skip_space();
            assert_eq!(reader.at, text.len(), "trailing JSON in {name}");
            value
        }

        fn assert_empty(differences: Vec<String>) {
            assert!(differences.is_empty(), "{}", differences.join("\n"));
        }

        #[derive(Default)]
        struct Comparisons {
            differences: Vec<String>,
        }

        impl Comparisons {
            fn equal<T: PartialEq + Debug>(
                &mut self,
                id: &str,
                mode: Option<ThemeMode>,
                field: &str,
                expected: T,
                actual: T,
            ) {
                if expected != actual {
                    let mode = mode.map_or("ALL", ThemeMode::name);
                    self.differences.push(format!(
                        "{id}, {mode}, {field}, expected={expected:?}, actual={actual:?}"
                    ));
                }
            }

            fn minimum(&mut self, field: &str, expected: usize, actual: usize) {
                let floor = format!("at least {expected}");
                let observed = if actual >= expected {
                    floor.clone()
                } else {
                    actual.to_string()
                };
                self.equal("generated", None, field, floor, observed);
            }
        }

        struct SchemeInput<'a> {
            id: &'a str,
            text: String,
            record: &'a Json,
        }

        struct Observation {
            modes: Vec<(ThemeMode, TintedConversion)>,
            failure: Option<TintedFailure>,
        }

        impl Observation {
            fn new(text: &str) -> Self {
                let modes: Vec<_> = ThemeMode::ENTRIES
                    .iter()
                    .map(|&mode| (mode, TintedSchemes::convert(text, mode)))
                    .collect();
                let failure = modes.iter().find_map(|(_, result)| match result {
                    TintedConversion::Rejected { failure }
                        if failure.rule() != TintedRule::VariantMismatch =>
                    {
                        Some(*failure)
                    }
                    _ => None,
                });
                Self { modes, failure }
            }
        }

        fn rule_name(failure: Option<TintedFailure>) -> &'static str {
            failure.map_or("parsed", |failure| failure.rule().name())
        }

        fn builder_verdict(entry: &Json) -> &'static str {
            let builder = entry.get("builder");
            if builder.flag("accepted") {
                "accepted"
            } else if builder.flag("filesystem") {
                "filesystem"
            } else {
                "rejected"
            }
        }

        fn mode_name(mode: ThemeMode) -> &'static str {
            match mode {
                ThemeMode::Light => "light",
                ThemeMode::Dark => "dark",
            }
        }

        fn sha256(bytes: &[u8]) -> String {
            Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect()
        }

        fn scheme_files(root: &Path, directory: &Path, paths: &mut BTreeSet<String>) {
            for entry in fs::read_dir(directory).expect("a readable corpus directory") {
                let entry = entry.expect("a readable corpus entry");
                let path = entry.path();
                if entry.file_type().expect("a file type").is_dir() {
                    scheme_files(root, &path, paths);
                } else if path.is_file() {
                    let name = path.to_string_lossy();
                    if name.ends_with(".yaml") || name.ends_with(".yml") {
                        let relative = path.strip_prefix(root).expect("a corpus path");
                        paths.insert(relative.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
        }

        struct SchemeOracle {
            cases: Json,
            record: Json,
            root: Option<PathBuf>,
        }

        impl SchemeOracle {
            /// Without the corpus, only the hand cases that carry their own text can be converted.
            fn without_corpus() -> Self {
                Self {
                    cases: resource("scheme-oracle-cases.json"),
                    record: resource("scheme-oracle.json"),
                    root: None,
                }
            }

            fn with_corpus() -> Self {
                let mut oracle = Self::without_corpus();
                let base = std::env::var_os(CORPUS_VARIABLE).unwrap_or_else(|| {
                    panic!(
                        "{CORPUS_VARIABLE} is required: the directory that ./gradlew :frontend:tintedCorpusSetup \
                         fills, frontend/build/tinted/corpus"
                    )
                });
                let root = PathBuf::from(base).join(oracle.record.string("corpusCommit"));
                assert!(
                    root.is_dir(),
                    "Pinned Tinted corpus directory is missing: {}",
                    root.display()
                );
                oracle.root = Some(root);
                oracle
            }

            fn root(&self) -> &Path {
                self.root.as_deref().expect(NEEDS_CORPUS)
            }

            fn inputs(&self) -> Vec<&str> {
                self.record.get("inputs").strings()
            }

            fn corpus_records(&self) -> &[Json] {
                self.record.objects("corpus")
            }

            fn corpus_by_path(&self) -> IndexMap<&str, &Json> {
                self.corpus_records()
                    .iter()
                    .map(|entry| (entry.string("path"), entry))
                    .collect()
            }

            fn hand(&self) -> &[Json] {
                self.cases.objects("hand")
            }

            fn convertible_hand(&self) -> Vec<&Json> {
                self.hand()
                    .iter()
                    .filter(|entry| self.root.is_some() || entry.object().contains_key("text"))
                    .collect()
            }

            fn hand_by_id(&self) -> IndexMap<&str, &Json> {
                self.record
                    .objects("hand")
                    .iter()
                    .map(|entry| (entry.string("id"), entry))
                    .collect()
            }

            fn classes(&self) -> &[Json] {
                self.cases.get("rules").objects("classes")
            }

            fn class_rules(&self) -> BTreeSet<&str> {
                self.classes()
                    .iter()
                    .flat_map(|group| group.get("rules").strings())
                    .collect()
            }

            fn identity(&self) -> Vec<String> {
                let mut checks = Comparisons::default();
                let stale =
                    "scheme oracle record is stale: rerun tintedTemplateCheck and copy by hand";
                let hand_by_id = self.hand_by_id();
                let projected: Vec<Json> = self
                    .record
                    .objects("hand")
                    .iter()
                    .map(|entry| {
                        Json::Object(
                            entry
                                .object()
                                .iter()
                                .filter(|(key, _)| {
                                    !["inputSha256", "builder", "variant"].contains(&key.as_str())
                                })
                                .map(|(key, value)| (key.clone(), value.clone()))
                                .collect(),
                        )
                    })
                    .collect();
                checks.equal(
                    "record",
                    None,
                    stale,
                    Json::Array(self.hand().to_vec()),
                    Json::Array(projected),
                );
                checks.equal(
                    "record",
                    None,
                    "hand ids are unique",
                    self.hand().len(),
                    hand_by_id.len(),
                );
                let config = self.cases.get("fuzz");
                checks.equal(
                    "record",
                    None,
                    &format!("{stale} (fuzz configuration)"),
                    config,
                    self.record.get("fuzzConfig"),
                );
                checks.equal(
                    "record",
                    None,
                    &format!("{stale} (seed)"),
                    config.get("seed"),
                    self.record.get("fuzzSeed"),
                );
                checks.equal(
                    "record",
                    None,
                    &format!("{stale} (count)"),
                    config.get("count"),
                    self.record.get("fuzzCount"),
                );
                checks.equal(
                    "record",
                    None,
                    "generated count",
                    config.get("count").int(),
                    self.record.objects("fuzz").len(),
                );
                checks.equal(
                    "record",
                    None,
                    "builder",
                    "tinted-builder-rust 0.21.0",
                    self.record.string("builder"),
                );
                let inputs = self.inputs();
                checks.equal("record", None, "input count", 18, inputs.len());
                checks.equal(
                    "record",
                    None,
                    "unique inputs",
                    inputs.len(),
                    inputs.iter().collect::<BTreeSet<_>>().len(),
                );
                let corpus_by_path = self.corpus_by_path();
                checks.equal(
                    "record",
                    None,
                    "corpus count",
                    571,
                    self.corpus_records().len(),
                );
                checks.equal(
                    "record",
                    None,
                    "unique corpus paths",
                    self.corpus_records().len(),
                    corpus_by_path.len(),
                );
                if let Some(root) = &self.root {
                    let mut paths = BTreeSet::new();
                    for system in ["base16", "base24"] {
                        scheme_files(root, &root.join(system), &mut paths);
                    }
                    let recorded: BTreeSet<String> =
                        corpus_by_path.keys().map(|path| path.to_string()).collect();
                    checks.equal("record", None, "corpus paths", paths, recorded);
                    for entry in self.corpus_records() {
                        let path = entry.string("path");
                        let bytes = fs::read(root.join(path)).expect("a readable corpus file");
                        checks.equal(
                            path,
                            None,
                            "sha256",
                            entry.string("sha256").to_owned(),
                            sha256(&bytes),
                        );
                    }
                }
                for entry in self.convertible_hand() {
                    let id = entry.string("id");
                    checks.equal(
                        id,
                        None,
                        "inputSha256",
                        hand_by_id[id].string("inputSha256").to_owned(),
                        sha256(self.hand_text(entry).as_bytes()),
                    );
                }
                if self.root.is_some() {
                    for entry in self.record.objects("fuzz") {
                        checks.equal(
                            entry.string("id"),
                            None,
                            "inputSha256",
                            entry.string("inputSha256").to_owned(),
                            sha256(self.fuzz_text(entry).as_bytes()),
                        );
                    }
                }
                checks.differences
            }

            fn corpus(&self) -> Vec<String> {
                let mut checks = Comparisons::default();
                for entry in self.corpus_records() {
                    let path = entry.string("path");
                    let input = SchemeInput {
                        id: path,
                        text: self.corpus_text(path),
                        record: entry,
                    };
                    let observed = self.compare(&input, &mut checks, None);
                    checks.equal(path, None, "parser", "parsed", rule_name(observed.failure));
                    checks.equal(path, None, "builder", "accepted", builder_verdict(entry));
                }
                checks.differences
            }

            fn hand_cases(&self) -> Vec<String> {
                let mut checks = Comparisons::default();
                let hand_by_id = self.hand_by_id();
                let corpus_by_path = self.corpus_by_path();
                for entry in self.convertible_hand() {
                    let id = entry.string("id");
                    let record = hand_by_id[id];
                    let input = SchemeInput {
                        id,
                        text: self.hand_text(entry),
                        record,
                    };
                    let base = entry
                        .get("base")
                        .str_or_null()
                        .map(|path| corpus_by_path[path]);
                    let expected = entry.string("expect");
                    let filesystem_base = if expected == "filesystem" {
                        base.map(|base| base.get("builder"))
                    } else {
                        None
                    };
                    let observed = self.compare(&input, &mut checks, filesystem_base);
                    match expected {
                        "accepted" | "filesystem" => {
                            checks.equal(id, None, "parser", "parsed", rule_name(observed.failure));
                            checks.equal(id, None, "builder", expected, builder_verdict(record));
                        }
                        _ => {
                            for (mode, result) in &observed.modes {
                                let actual = match result {
                                    TintedConversion::Rejected { failure } => failure.rule().name(),
                                    TintedConversion::Definition { .. } => "parsed",
                                };
                                checks.equal(id, Some(*mode), "expected rule", expected, actual);
                            }
                            checks.equal(
                                id,
                                None,
                                "filesystem permitted",
                                false,
                                record.get("builder").flag("filesystem"),
                            );
                        }
                    }
                }
                checks.differences
            }

            fn generated(&self) -> Vec<String> {
                let mut checks = Comparisons::default();
                let (mut accepted, mut rejected, mut divergent) = (0, 0, 0);
                for entry in self.record.objects("fuzz") {
                    let input = SchemeInput {
                        id: entry.string("id"),
                        text: self.fuzz_text(entry),
                        record: entry,
                    };
                    let observed = self.compare(&input, &mut checks, None);
                    match builder_verdict(entry) {
                        "accepted" if observed.failure.is_none() => accepted += 1,
                        "accepted" => divergent += 1,
                        "filesystem" if observed.failure.is_some() => divergent += 1,
                        "rejected" => rejected += 1,
                        _ => {}
                    }
                }
                checks.minimum("accepted by both", 50, accepted);
                checks.minimum("rejected by builder", 50, rejected);
                checks.minimum("documented divergences", 1, divergent);
                checks.differences
            }

            fn partition(&self) -> Vec<String> {
                let mut checks = Comparisons::default();
                let rules = self.cases.get("rules");
                let mut grouped = rules.get("builderRejects").strings();
                grouped.extend(
                    self.classes()
                        .iter()
                        .flat_map(|group| group.get("rules").strings()),
                );
                grouped.extend(rules.get("mode").strings());
                let names: BTreeSet<&str> =
                    TintedRule::ENTRIES.iter().map(|rule| rule.name()).collect();
                checks.equal(
                    "rules",
                    None,
                    "partition",
                    names.clone(),
                    grouped.iter().copied().collect(),
                );
                let mut counts: IndexMap<&str, usize> = IndexMap::new();
                for rule in &grouped {
                    *counts.entry(rule).or_default() += 1;
                }
                for (rule, count) in counts {
                    checks.equal(rule, None, "group count", 1, count);
                }
                checks.equal(
                    "rules",
                    None,
                    "mode",
                    vec![TintedRule::VariantMismatch.name()],
                    rules.get("mode").strings(),
                );
                let expected: BTreeSet<&str> = self
                    .hand()
                    .iter()
                    .map(|entry| entry.string("expect"))
                    .filter(|expect| *expect != "accepted" && *expect != "filesystem")
                    .collect();
                let mut covered = names;
                covered.remove(TintedRule::VariantMismatch.name());
                checks.equal("hand", None, "rule coverage", covered, expected);
                checks.differences
            }

            fn witnesses(&self) -> Vec<String> {
                let mut checks = Comparisons::default();
                let hand_by_id = self.hand_by_id();
                let actual: IndexMap<&str, &str> = self
                    .hand()
                    .iter()
                    .filter_map(|entry| {
                        let id = entry.string("id");
                        let failure = Observation::new(&self.hand_text(entry)).failure?;
                        (builder_verdict(hand_by_id[id]) == "accepted")
                            .then_some((id, failure.rule().name()))
                    })
                    .collect();
                let listed: BTreeSet<&str> = self
                    .classes()
                    .iter()
                    .flat_map(|group| group.get("witnesses").object().keys().map(String::as_str))
                    .collect();
                let mut ids: Vec<&str> = listed.iter().copied().collect();
                ids.extend(actual.keys().filter(|id| !listed.contains(*id)));
                for id in ids {
                    checks.equal(
                        id,
                        None,
                        "witness membership",
                        listed.contains(id),
                        actual.contains_key(id),
                    );
                }
                for group in self.classes() {
                    let rules = group.get("rules").strings();
                    for (id, phrase) in group.get("witnesses").object() {
                        checks.equal(
                            id,
                            None,
                            &format!("witness class {}", group.string("id")),
                            true,
                            actual
                                .get(id.as_str())
                                .is_some_and(|rule| rules.contains(rule)),
                        );
                        checks.equal(
                            id,
                            None,
                            "witness phrase",
                            true,
                            group.string("docs").contains(phrase.str()),
                        );
                    }
                }
                checks.differences
            }

            fn compare(
                &self,
                input: &SchemeInput,
                checks: &mut Comparisons,
                filesystem_base: Option<&Json>,
            ) -> Observation {
                let observed = Observation::new(&input.text);
                let builder = input.record.get("builder");
                if let Some(failure) = observed.failure {
                    for (mode, result) in &observed.modes {
                        let other = match result {
                            TintedConversion::Rejected { failure } => Some(*failure),
                            TintedConversion::Definition { .. } => None,
                        };
                        let mode = Some(*mode);
                        checks.equal(
                            input.id,
                            mode,
                            "non-mode rule",
                            Some(failure.rule()),
                            other.map(|f| f.rule()),
                        );
                        checks.equal(
                            input.id,
                            mode,
                            "non-mode kind",
                            Some(failure.kind()),
                            other.map(|f| f.kind()),
                        );
                        checks.equal(
                            input.id,
                            mode,
                            "non-mode line",
                            failure.line(),
                            other.and_then(|f| f.line()),
                        );
                    }
                    if builder.flag("accepted") || builder.flag("filesystem") {
                        checks.equal(
                            input.id,
                            None,
                            &format!("documented rejection {}", failure.rule().name()),
                            true,
                            self.class_rules().contains(failure.rule().name()),
                        );
                    }
                } else {
                    checks.equal(
                        input.id,
                        None,
                        "builder rejected parser acceptance",
                        true,
                        builder.flag("accepted") || builder.flag("filesystem"),
                    );
                    self.compare_modes(input, &observed, builder, filesystem_base, checks);
                }
                observed
            }

            fn compare_modes(
                &self,
                input: &SchemeInput,
                observed: &Observation,
                builder: &Json,
                filesystem_base: Option<&Json>,
                checks: &mut Comparisons,
            ) {
                let variant = input.record.get("variant");
                let present = variant.flag("present");
                let declared = variant.get("value").str_or_null();
                if present {
                    checks.equal(
                        input.id,
                        None,
                        "declared variant",
                        true,
                        matches!(declared, Some("light" | "dark")),
                    );
                }
                if present && builder.flag("accepted") {
                    checks.equal(
                        input.id,
                        None,
                        "builder selector",
                        declared,
                        Some(builder.string("selector")),
                    );
                }
                let inputs = self.inputs();
                let mut rendered: Vec<Vec<(&str, &str)>> = Vec::new();
                for (mode, result) in &observed.modes {
                    let accepts = !present || declared == Some(mode_name(*mode));
                    let shown = Some(*mode);
                    match result {
                        TintedConversion::Definition { css } => {
                            checks.equal(input.id, shown, "mode accepts", true, accepts);
                            let rows: Vec<(&str, &str)> =
                                css.split('\n').filter_map(super::declaration).collect();
                            checks.equal(
                                input.id,
                                shown,
                                "whole-output shape",
                                true,
                                super::has_shape(css, *mode),
                            );
                            let names: Vec<&str> = rows.iter().map(|(name, _)| *name).collect();
                            checks.equal(input.id, shown, "declaration order", &inputs, &names);
                            let values = if builder.flag("accepted") {
                                Some(builder)
                            } else {
                                filesystem_base
                            };
                            if let Some(expected) =
                                values.map(|values| values.get("values").strings())
                            {
                                for (index, name) in inputs.iter().enumerate() {
                                    checks.equal(
                                        input.id,
                                        shown,
                                        name,
                                        Some(expected[index]),
                                        rows.get(index).map(|(_, hex)| *hex),
                                    );
                                }
                            }
                            rendered.push(rows);
                        }
                        TintedConversion::Rejected { failure } => {
                            let verdict = if accepts {
                                "accepted"
                            } else {
                                "VARIANT_MISMATCH"
                            };
                            checks.equal(
                                input.id,
                                shown,
                                "mode verdict",
                                verdict,
                                failure.rule().name(),
                            );
                        }
                    }
                }
                if !present {
                    checks.equal(input.id, None, "accepts in both modes", 2, rendered.len());
                    checks.equal(
                        input.id,
                        None,
                        "mode-independent declarations",
                        rendered.first(),
                        rendered.last(),
                    );
                }
            }

            fn hand_text(&self, entry: &Json) -> String {
                if let Some(text) = entry.object().get("text") {
                    return text.str().to_owned();
                }
                let id = entry.string("id");
                entry.get("replace").array().iter().fold(
                    self.corpus_text(entry.string("base")),
                    |text, pair| {
                        let [old, replacement] = pair.strings()[..] else {
                            panic!("a replacement pair for {id}");
                        };
                        assert!(
                            !old.is_empty() && text.contains(old),
                            "Replacement target missing for {id}"
                        );
                        text.replacen(old, replacement, 1)
                    },
                )
            }

            /// Edits count UTF-16 units, as Kotlin string offsets do.
            fn fuzz_text(&self, entry: &Json) -> String {
                let mut units: Vec<u16> = self
                    .corpus_text(entry.string("base"))
                    .encode_utf16()
                    .collect();
                for edit in entry.get("edits").array() {
                    let triple = edit.array();
                    let (offset, count) = (triple[0].int(), triple[1].int());
                    assert!(offset <= units.len() && count <= units.len() - offset);
                    units.splice(offset..offset + count, triple[2].str().encode_utf16());
                }
                String::from_utf16(&units).expect("fuzz edits that keep surrogate pairs whole")
            }

            fn corpus_text(&self, path: &str) -> String {
                fs::read_to_string(self.root().join(path)).expect("a readable corpus file")
            }
        }

        #[test]
        fn the_scheme_oracle_record_matches_its_self_contained_sources() {
            assert_empty(SchemeOracle::without_corpus().identity());
        }

        #[test]
        fn hand_written_self_contained_edge_cases_match_the_builder_and_their_expected_verdict() {
            let oracle = SchemeOracle::without_corpus();
            assert!(
                oracle.convertible_hand().len() >= 20,
                "too few self-contained hand cases"
            );
            assert_empty(oracle.hand_cases());
        }

        #[test]
        fn the_rule_groups_partition_the_rules_and_the_hand_cases_name_every_rule() {
            assert_empty(SchemeOracle::without_corpus().partition());
        }

        #[test]
        #[ignore = "needs the pinned Tinted corpus in PLAINBASE_TEST_TINTED_CORPUS"]
        fn the_scheme_oracle_record_matches_its_sources() {
            assert_empty(SchemeOracle::with_corpus().identity());
        }

        #[test]
        #[ignore = "needs the pinned Tinted corpus in PLAINBASE_TEST_TINTED_CORPUS"]
        fn every_pinned_corpus_scheme_converts_like_the_tinted_template() {
            assert_empty(SchemeOracle::with_corpus().corpus());
        }

        #[test]
        #[ignore = "needs the pinned Tinted corpus in PLAINBASE_TEST_TINTED_CORPUS"]
        fn hand_written_edge_cases_match_the_builder_and_their_expected_verdict() {
            assert_empty(SchemeOracle::with_corpus().hand_cases());
        }

        #[test]
        #[ignore = "needs the pinned Tinted corpus in PLAINBASE_TEST_TINTED_CORPUS"]
        fn generated_edge_cases_never_accept_what_the_builder_rejects() {
            assert_empty(SchemeOracle::with_corpus().generated());
        }

        #[test]
        #[ignore = "needs the pinned Tinted corpus in PLAINBASE_TEST_TINTED_CORPUS"]
        fn every_builder_accepted_rejection_is_a_documented_witness_of_its_rule_class() {
            assert_empty(SchemeOracle::with_corpus().witnesses());
        }
    }
}
