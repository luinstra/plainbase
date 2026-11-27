//! Port of `OkfHeaderOracle.kt`.
//!
//! Test-only YAML representation oracle for the exact OKF frontmatter header.

use std::borrow::Cow;
use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::str::{self, Utf8Error};
use std::sync::LazyLock;

use regex::{Regex, RegexSet};
use yaml_rust2::parser::{Event, Parser, Tag};
use yaml_rust2::scanner::{ScanError, Scanner, TScalarStyle, Token, TokenType};

const YAML_TAG_PREFIX: &str = "tag:yaml.org,2002:";
const STRING_TAG: &str = "tag:yaml.org,2002:str";

static EXACT_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    // The final alternative keeps the JVM regex's end-of-input match before a final line terminator.
    Regex::new(r"(?s)\A\u{FEFF}?---\r?\n(.*?)\r?\n---(?:\r?\n|[\r\u{85}\u{2028}\u{2029}]?\z)")
        .expect("literal frontmatter expression")
});

/// A composed node's tag and its decoded text when it is a scalar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderNode {
    tag: Cow<'static, str>,
    scalar: Option<String>,
}

impl HeaderNode {
    pub fn tag(&self) -> &str {
        &self.tag
    }

    #[must_use]
    pub fn scalar_value(&self) -> Option<&str> {
        self.scalar.as_deref()
    }
}

/// The outer mapping preserves every entry, including duplicate and non-scalar keys.
#[derive(Debug)]
pub struct MappingNode {
    entries: Vec<(HeaderNode, HeaderNode)>,
}

impl MappingNode {
    /// Finds the value of a scalar key only if it occurs exactly once.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&HeaderNode> {
        let mut values = self
            .entries
            .iter()
            .filter_map(|(name, value)| (name.scalar_value() == Some(key)).then_some(value));
        let value = values.next()?;
        values.next().is_none().then_some(value)
    }

    #[must_use]
    pub fn string_value(&self, key: &str) -> Option<&str> {
        let value = self.get(key)?;
        if value.tag() == STRING_TAG {
            value.scalar_value()
        } else {
            None
        }
    }
}

#[derive(Debug)]
pub enum HeaderError {
    InvalidUtf8(Utf8Error),
    ExactFences,
    NonPrintable(char),
    Yaml(ScanError),
    ExpectedMapping,
    ExpectedType,
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8(error) => error.fmt(f),
            Self::ExactFences => f.write_str("Expected exact frontmatter fences"),
            Self::NonPrintable(character) => {
                write!(
                    f,
                    "Non-printable YAML header character U+{:04X}",
                    *character as u32
                )
            }
            Self::Yaml(error) => error.fmt(f),
            Self::ExpectedMapping => f.write_str("Expected one YAML mapping"),
            Self::ExpectedType => f.write_str("Expected nonempty string type"),
        }
    }
}

impl Error for HeaderError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidUtf8(error) => Some(error),
            Self::Yaml(error) => Some(error),
            _ => None,
        }
    }
}

/// Decode the document strictly and compose only the fenced header. This never constructs
/// application objects or reads the Markdown body as YAML.
pub fn independent_header(bytes: &[u8]) -> Result<MappingNode, HeaderError> {
    let text = str::from_utf8(bytes).map_err(HeaderError::InvalidUtf8)?;
    let header = EXACT_HEADER
        .captures(text)
        .and_then(|capture| capture.get(1))
        .ok_or(HeaderError::ExactFences)?
        .as_str();
    // The scanner accepts some raw noncharacters. Apply the reference reader's printable set
    // to source characters before parsing, where escapes and body bytes are still separate.
    if let Some(character) = header.chars().find(|&character| !is_printable(character)) {
        return Err(HeaderError::NonPrintable(character));
    }
    parse_mapping(header)
}

pub fn independent_header_type(bytes: &[u8]) -> Result<String, HeaderError> {
    independent_header(bytes)?
        .string_value("type")
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or(HeaderError::ExpectedType)
}

fn is_printable(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\r' | ' '..='~' | '\u{85}' | '\u{a0}'..='\u{d7ff}'
            | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'
    )
}

fn parse_mapping(header: &str) -> Result<MappingNode, HeaderError> {
    let mut parser = Parser::new_from_str(header);
    let mut source_positions = header.char_indices().enumerate();
    let mut documents = 0;
    let mut root_is_mapping = false;
    let mut depth = 0_usize;
    let mut collection_aliases = 0;
    let mut anchors: HashMap<usize, HeaderNode> = HashMap::new();
    let mut key = None;
    let mut entries = Vec::new();

    loop {
        let (event, mark) = parser.next_token().map_err(HeaderError::Yaml)?;
        let yaml_error = |message: &str| HeaderError::Yaml(ScanError::new(mark, message));
        // The composer uses the default code-point, nesting and collection-alias limits.
        if mark.index() > 3_145_728 {
            return Err(yaml_error("YAML header exceeds the code point limit"));
        }
        if depth > 50
            && matches!(
                event,
                Event::MappingStart(..) | Event::SequenceStart(..) | Event::Scalar(..)
            )
        {
            return Err(yaml_error("Nesting Depth exceeded max 50"));
        }
        let (anchor, node, collection) = match event {
            Event::StreamEnd => break,
            Event::DocumentStart => {
                documents += 1;
                root_is_mapping = false;
                anchors.clear();
                continue;
            }
            Event::MappingEnd | Event::SequenceEnd => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| yaml_error("Unexpected end of YAML collection"))?;
                continue;
            }
            Event::MappingStart(anchor, tag) => {
                root_is_mapping |= depth == 0;
                let tag = resolve_tag(tag, |_| "tag:yaml.org,2002:map", yaml_error)?;
                (anchor, HeaderNode { tag, scalar: None }, true)
            }
            Event::SequenceStart(anchor, tag) => {
                let tag = resolve_tag(tag, |_| "tag:yaml.org,2002:seq", yaml_error)?;
                (anchor, HeaderNode { tag, scalar: None }, true)
            }
            Event::Scalar(mut value, style, anchor, tag) => {
                let quoted = matches!(
                    style,
                    TScalarStyle::SingleQuoted | TScalarStyle::DoubleQuoted
                );
                // Scanner indices count characters. Advance once through the original byte offsets.
                if quoted
                    && value.contains('\u{85}')
                    && let Some((_, (offset, _))) =
                        source_positions.find(|&(index, _)| index == mark.index())
                    && let Some(folded) = fold_raw_nel(&header[offset..])?
                {
                    value = folded;
                }
                let implicit = |non_specific| {
                    if non_specific || style == TScalarStyle::Plain {
                        plain_scalar_tag(&value)
                    } else {
                        STRING_TAG
                    }
                };
                let tag = resolve_tag(tag, implicit, yaml_error)?;
                let node = HeaderNode {
                    tag,
                    scalar: Some(value),
                };
                (anchor, node, false)
            }
            Event::Alias(anchor) => {
                let node = anchors
                    .get(&anchor)
                    .ok_or_else(|| yaml_error("Undefined anchor"))?;
                if node.scalar.is_none() {
                    collection_aliases += 1;
                    if collection_aliases > 50 {
                        return Err(yaml_error("Too many aliases for YAML collections"));
                    }
                }
                (0, node.clone(), false)
            }
            _ => continue,
        };
        if anchor != 0 {
            anchors.insert(anchor, node.clone());
        }
        if documents == 1 && root_is_mapping && depth == 1 {
            if let Some(key) = key.take() {
                entries.push((key, node));
            } else {
                key = Some(node);
            }
        }
        // Nested structures are fully parsed. Only their kind and tag can matter to root lookup.
        depth += usize::from(collection);
    }

    if documents == 1 && root_is_mapping {
        Ok(MappingNode { entries })
    } else {
        Err(HeaderError::ExpectedMapping)
    }
}

fn fold_raw_nel(quoted_source: &str) -> Result<Option<String>, HeaderError> {
    static QUOTED_SCALAR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)\A(?:"(?:[^"\\]|\\.)*"|'(?:[^']|'')*')"#)
            .expect("literal quoted scalar expression")
    });
    let Some(raw) = QUOTED_SCALAR
        .find(quoted_source)
        .map(|scalar| scalar.as_str())
        .filter(|scalar| scalar.contains('\u{85}'))
    else {
        return Ok(None);
    };
    // Scan this scalar alone so YAML 1.2 block indentation does not affect YAML 1.1 NEL folding.
    // Normalizing source characters leaves escapes such as \N for the scanner to decode.
    let normalized = raw.replace("\r\u{85}", "\n\n").replace('\u{85}', "\n");
    let mut scanner = Scanner::new(normalized.chars());
    scanner.next_token().map_err(HeaderError::Yaml)?; // StreamStart
    match scanner.next_token().map_err(HeaderError::Yaml)? {
        Some(Token(_, TokenType::Scalar(_, value))) => Ok(Some(value)),
        _ => Ok(None),
    }
}

fn resolve_tag(
    tag: Option<Tag>,
    implicit: impl FnOnce(bool) -> &'static str,
    yaml_error: impl FnOnce(&str) -> HeaderError,
) -> Result<Cow<'static, str>, HeaderError> {
    let Some(tag) = tag else {
        return Ok(implicit(false).into());
    };
    let mut name = tag.handle;
    name.push_str(&tag.suffix);
    if name == "!" {
        // A non-specific tag explicitly requests plain resolution, even on a quoted scalar.
        return Ok(implicit(true).into());
    }
    if let Some(suffix) = name.strip_prefix(YAML_TAG_PREFIX)
        && !matches!(
            suffix,
            "binary"
                | "bool"
                | "float"
                | "int"
                | "map"
                | "null"
                | "omap"
                | "pairs"
                | "seq"
                | "set"
                | "str"
                | "timestamp"
        )
    {
        return Err(yaml_error(&format!("Global tag is not allowed: {name}")));
    }
    Ok(name.into())
}

fn plain_scalar_tag(value: &str) -> &'static str {
    // YAML 1.1 resolves plain scalars before comparing their tags. Keep the resolver's precedence
    // and length limits so, for instance, a long digit string remains a string.
    static PATTERNS: LazyLock<RegexSet> = LazyLock::new(|| {
        RegexSet::new([
            r"\A(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)\z",
            r"\A[-+]?(?:0b_*[01][01_]*|0_*[0-7][0-7_]*|0|[1-9][0-9_]*|0x_*[0-9a-fA-F][0-9a-fA-F_]*|[1-9][0-9_]*(?::[0-5]?[0-9])+)\z",
            r"\A(?:[-+]?(?:[0-9][0-9_]*\.[0-9_]*(?:[eE][-+]?[0-9]+)?|[0-9][0-9_]*[eE][-+]?[0-9]+|\.[0-9_]+(?:[eE][-+]?[0-9]+)?|[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|\.(?:inf|Inf|INF))|\.(?:nan|NaN|NAN))\z",
            r"\A<<\z",
            r"\A(?:~|null|Null|NULL)?\z",
            r"\A(?:[0-9]{4}-[0-9]{2}-[0-9]{2}|[0-9]{4}-[0-9]{1,2}-[0-9]{1,2}(?:[Tt]|[ \t]+)[0-9]{1,2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]*)?(?:[ \t]*(?:Z|[-+][0-9]{1,2}(?::[0-9]{2})?))?)\z",
            r"\A[!&*]\z",
        ])
        .expect("literal scalar expressions")
    });
    const TAGS: [(&str, usize); 7] = [
        ("tag:yaml.org,2002:bool", 10),
        ("tag:yaml.org,2002:int", 1024),
        ("tag:yaml.org,2002:float", 1024),
        ("tag:yaml.org,2002:merge", 10),
        ("tag:yaml.org,2002:null", 10),
        ("tag:yaml.org,2002:timestamp", 50),
        ("tag:yaml.org,2002:yaml", 10),
    ];
    // Any match is ASCII, so the byte length here also counts its UTF-16 units.
    PATTERNS
        .matches(value)
        .into_iter()
        .map(|index| TAGS[index])
        .find_map(|(tag, limit)| (value.len() <= limit).then_some(tag))
        .unwrap_or(STRING_TAG)
}
