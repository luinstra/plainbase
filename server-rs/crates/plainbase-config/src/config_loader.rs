//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ConfigLoader.kt`.

use std::cell::Cell;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;

use indexmap::IndexMap;
use toml_edit::{Document, Item, Table, Value};
use toml_parser::decoder::Encoding;
use toml_parser::parser::{EventReceiver, RecursionGuard, ValidateWhitespace, parse_document};
use toml_parser::{ErrorSink, ParseError, Source, Span};

use crate::config_boot_inspector::path_text;

// The syntax pre-pass bounds value nesting and records the position of the first overlong key.
// `Document::parse` rejects keys with more than 80 segments. This stack covers the bounded
// recursion needed to parse and drop complete or partial trees.
const PARSER_STACK_SIZE: usize = 32 * 1024 * 1024;

// The nesting limit `Document::parse` applies to arrays and inline tables.
const VALUE_NESTING_LIMIT: u32 = 80;

// The maximum number of segments `Document::parse` accepts in one key.
const KEY_SEGMENT_LIMIT: usize = 80;

/// A source location with a zero-based byte offset and one-based line and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TomlPosition {
    /// Offset into the original input bytes.
    pub byte_offset: usize,
    /// Line number delimited by LF, including in CRLF input.
    pub line: usize,
    /// Column measured in Unicode scalar values, excluding a leading BOM.
    pub column: usize,
}

impl fmt::Display for TomlPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// Failure to parse a TOML configuration document.
#[derive(Debug, thiserror::Error)]
pub enum TomlParseError {
    /// The document is not valid TOML.
    #[error("{path}:{position}: invalid TOML", path = path_text(path))]
    Syntax {
        /// The source of the malformed document.
        path: PathBuf,
        /// The parser's error location, with a document-start fallback for unlocated errors.
        position: TomlPosition,
    },
    /// The document is not valid UTF-8.
    #[error("{path}:{position}: invalid UTF-8 at byte {offset}", path = path_text(path), offset = position.byte_offset)]
    InvalidUtf8 {
        /// The source of the malformed document.
        path: PathBuf,
        /// The end of the valid UTF-8 prefix, including the original byte offset.
        position: TomlPosition,
    },
    /// The parser thread could not be started.
    #[error("{path}: could not start TOML parser thread", path = path_text(path))]
    Spawn {
        /// The source document that could not be parsed.
        path: PathBuf,
        /// The operating system error from starting the thread.
        #[source]
        source: io::Error,
    },
}

/// An ordered tree of literal configuration values and their source locations.
///
/// General tree walks must be iterative because valid input can produce a tree about 6,600 levels deep.
#[derive(Debug)]
pub struct TomlTree {
    origin: PathBuf,
    root: TomlTable,
}

impl TomlTree {
    /// Parses the bytes of a TOML configuration document from the given origin.
    ///
    /// TOML strings are literal configuration inputs, with no interpolation or file includes.
    pub fn parse(origin: &Path, bytes: &[u8]) -> Result<Self, TomlParseError> {
        let source = std::str::from_utf8(bytes).map_err(|error| {
            let offset = error.valid_up_to();
            let prefix = std::str::from_utf8(&bytes[..offset]).unwrap_or_default();
            TomlParseError::InvalidUtf8 {
                path: origin.to_owned(),
                position: SourcePositions::new(prefix).at(offset),
            }
        })?;
        thread::scope(|scope| {
            let parser = thread::Builder::new()
                .name("toml-config-parser".into())
                .stack_size(PARSER_STACK_SIZE)
                .spawn_scoped(scope, || {
                    let positions = SourcePositions::new(source);
                    let overlong_key =
                        precheck_syntax(source).map_err(|offset| TomlParseError::Syntax {
                            path: origin.to_owned(),
                            position: positions.at(offset),
                        })?;
                    let document = Document::parse(source).map_err(|error| {
                        // The parser's message and source excerpt can carry credentials.
                        let offset = error.span().map(|span| span.start).or(overlong_key);
                        TomlParseError::Syntax {
                            path: origin.to_owned(),
                            position: positions.at(offset.unwrap_or(0)),
                        }
                    })?;
                    Ok(Self {
                        origin: origin.to_owned(),
                        root: positions.table(document.into_table()).map_err(|position| {
                            TomlParseError::Syntax {
                                path: origin.to_owned(),
                                position,
                            }
                        })?,
                    })
                })
                .map_err(|source| TomlParseError::Spawn {
                    path: origin.to_owned(),
                    source,
                })?;
            parser
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        })
    }

    /// Returns the source of this configuration document.
    pub fn origin(&self) -> &Path {
        &self.origin
    }

    /// Returns the top-level configuration entries in document order.
    pub fn root(&self) -> &TomlTable {
        &self.root
    }
}

impl fmt::Display for TomlTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TOML configuration from {}", path_text(&self.origin))
    }
}

impl Drop for TomlTree {
    fn drop(&mut self) {
        // Dotted keys inside nested inline tables can make the tree much deeper than the parser's nesting limit.
        let mut pending: Vec<_> = std::mem::take(&mut self.root.0).into_values().collect();
        while let Some(node) = pending.pop() {
            match node.value {
                TomlValue::Table(table) => pending.extend(table.0.into_values()),
                TomlValue::Array(nodes) => pending.extend(nodes),
                _ => {}
            }
        }
    }
}

/// Checks event syntax and records the first overlong key's location because the tree parser omits it.
///
/// After a syntax error the parser recovers and keeps going, but its count of open arrays and
/// inline tables can then drift below zero, so a later line could nest without bound. Refusing
/// every open after the first error, or past the nesting limit, bounds this pass. The receivers
/// match `Document::parse`'s own, so the first error is the one it would report.
fn precheck_syntax(source: &str) -> Result<Option<usize>, usize> {
    let first = Cell::new(None);
    let source = Source::new(source);
    let tokens = source.lex().into_vec();
    let mut opens = OpenUntilError {
        first_error: &first,
        key_segments: 0,
        overlong_key: None,
    };
    let mut whitespace = ValidateWhitespace::new(&mut opens, source);
    let mut receiver = RecursionGuard::new(&mut whitespace, VALUE_NESTING_LIMIT);
    parse_document(&tokens, &mut receiver, &mut FirstError(&first));
    first.get().map_or(Ok(opens.overlong_key), Err)
}

/// Keeps only the offset of the first reported error.
struct FirstError<'a>(&'a Cell<Option<usize>>);

impl ErrorSink for FirstError<'_> {
    fn report_error(&mut self, error: ParseError) {
        if self.0.get().is_none() {
            self.0
                .set(Some(error.unexpected().map_or(0, |span| span.start())));
        }
    }
}

/// Bounds error recovery and tracks dotted key locations.
struct OpenUntilError<'a> {
    first_error: &'a Cell<Option<usize>>,
    key_segments: usize,
    overlong_key: Option<usize>,
}

impl EventReceiver for OpenUntilError<'_> {
    fn inline_table_open(&mut self, _: Span, _: &mut dyn ErrorSink) -> bool {
        self.first_error.get().is_none()
    }

    fn array_open(&mut self, _: Span, _: &mut dyn ErrorSink) -> bool {
        self.first_error.get().is_none()
    }

    fn simple_key(&mut self, span: Span, _: Option<Encoding>, _: &mut dyn ErrorSink) {
        self.key_segments += 1;
        if self.key_segments > KEY_SEGMENT_LIMIT && self.overlong_key.is_none() {
            self.overlong_key = Some(span.start());
        }
    }

    fn key_val_sep(&mut self, _: Span, _: &mut dyn ErrorSink) {
        self.key_segments = 0;
    }

    fn std_table_close(&mut self, _: Span, _: &mut dyn ErrorSink) {
        self.key_segments = 0;
    }

    fn array_table_close(&mut self, _: Span, _: &mut dyn ErrorSink) {
        self.key_segments = 0;
    }
}

/// Configuration entries in order of first appearance in the document.
pub struct TomlTable(IndexMap<String, TomlNode>);

impl TomlTable {
    /// Finds a literal key in this table, including a quoted key containing dots.
    pub fn get(&self, key: &str) -> Option<&TomlNode> {
        self.0.get(key)
    }

    /// Iterates over keys and their values in document order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &TomlNode)> {
        self.0.iter().map(|(key, node)| (key.as_str(), node))
    }

    fn ordered(mut entries: IndexMap<String, TomlNode>) -> Self {
        // An implicit table can be declared explicitly later. Keep its rank from its first appearance.
        entries.sort_by(|_, a, _, b| a.position.byte_offset.cmp(&b.position.byte_offset));
        Self(entries)
    }
}

impl fmt::Debug for TomlTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TomlTable").finish_non_exhaustive()
    }
}

/// A literal value with its position in the document returned by `TomlTree::origin`.
#[derive(Debug)]
pub struct TomlNode {
    position: TomlPosition,
    value: TomlValue,
}

impl TomlNode {
    /// Returns the value's location, or the table's first appearance for a table entry.
    pub fn position(&self) -> TomlPosition {
        self.position
    }

    /// Returns the literal value for decoding.
    pub fn value(&self) -> &TomlValue {
        &self.value
    }
}

/// TOML value kinds before any configuration-specific type checks or coercion.
pub enum TomlValue {
    /// A string decoded according to TOML quoting and escapes.
    String(String),
    /// A signed 64-bit TOML integer.
    Integer {
        /// The parsed integer.
        value: i64,
        /// The exact token from the document.
        spelling: Box<str>,
    },
    /// A TOML floating-point number, including infinities and NaN.
    Float {
        /// The parsed floating-point number.
        value: f64,
        /// The exact token from the document.
        spelling: Box<str>,
    },
    /// A TOML boolean.
    Boolean(bool),
    /// A TOML date, time, or date-time.
    Datetime(toml_edit::Datetime),
    /// An array of values or of table declarations, in document order.
    Array(Vec<TomlNode>),
    /// A table, including inline tables and tables formed by dotted keys.
    Table(TomlTable),
}

impl TomlValue {
    /// Returns the original spelling of an integer or float, excluding surrounding whitespace.
    pub fn numeric_spelling(&self) -> Option<&str> {
        match self {
            Self::Integer { spelling, .. } | Self::Float { spelling, .. } => Some(spelling),
            _ => None,
        }
    }
}

impl fmt::Debug for TomlValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Any value may be sensitive until the decoder knows which input it belongs to.
        f.debug_struct("TomlValue").finish_non_exhaustive()
    }
}

struct SourcePositions<'a> {
    source: &'a str,
    line_starts: Vec<usize>,
    continuation_bytes: Vec<usize>,
}

enum BuildNode {
    Visit(Item),
    Table { offset: usize, keys: Vec<String> },
    Array { offset: usize, len: usize },
}

impl BuildNode {
    fn queue_entries(
        pending: &mut Vec<Self>,
        entries: impl Iterator<Item = (String, Item)>,
    ) -> Vec<String> {
        entries
            .filter(|(_, item)| !item.is_none())
            .map(|(key, item)| {
                pending.push(Self::Visit(item));
                key
            })
            .collect()
    }

    fn queue_table(
        pending: &mut Vec<Self>,
        offset: usize,
        entries: impl Iterator<Item = (String, Item)>,
    ) {
        let start = pending.len();
        let keys = Self::queue_entries(pending, entries);
        pending.insert(start, Self::Table { offset, keys });
    }

    fn queue_array(pending: &mut Vec<Self>, offset: usize, items: impl Iterator<Item = Item>) {
        let start = pending.len();
        pending.extend(items.map(Self::Visit));
        let len = pending.len() - start;
        pending.insert(start, Self::Array { offset, len });
    }
}

impl<'a> SourcePositions<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            line_starts: std::iter::once(0)
                .chain(source.match_indices('\n').map(|(offset, _)| offset + 1))
                .collect(),
            continuation_bytes: source
                .bytes()
                .enumerate()
                .filter_map(|(offset, byte)| (byte & 0xc0 == 0x80).then_some(offset))
                .collect(),
        }
    }

    fn at(&self, byte_offset: usize) -> TomlPosition {
        let line = self
            .line_starts
            .partition_point(|&start| start <= byte_offset);
        let column_start = self.line_starts[line - 1];
        let char_boundary = self.source.floor_char_boundary(byte_offset);
        // Only the first byte of each Unicode scalar contributes to the column.
        let continuations_before_line = self
            .continuation_bytes
            .partition_point(|&offset| offset < column_start);
        let continuations_before_column = self
            .continuation_bytes
            .partition_point(|&offset| offset < char_boundary);
        let continuations_on_line = continuations_before_column - continuations_before_line;
        let bom_column =
            usize::from(line == 1 && char_boundary > 0 && self.source.starts_with('\u{feff}'));
        TomlPosition {
            byte_offset,
            line,
            column: char_boundary - column_start - continuations_on_line - bom_column + 1,
        }
    }

    fn table(&self, table: Table) -> Result<TomlTable, TomlPosition> {
        // Consume the parser tree on a work stack so deeply nested tables need no recursive walk or drop.
        let mut pending = Vec::new();
        let root_keys = BuildNode::queue_entries(&mut pending, table.into_iter());
        let mut nodes = Vec::new();
        while let Some(task) = pending.pop() {
            let (offset, value) = match task {
                BuildNode::Table { offset, keys } => {
                    let children = nodes.drain(nodes.len() - keys.len()..).rev();
                    let table = TomlTable::ordered(keys.into_iter().zip(children).collect());
                    (offset, TomlValue::Table(table))
                }
                BuildNode::Array { offset, len } => {
                    // The work stack visits siblings in reverse input order.
                    let children = nodes.drain(nodes.len() - len..).rev().collect();
                    (offset, TomlValue::Array(children))
                }
                BuildNode::Visit(item) => {
                    let span = item.span();
                    let offset = span.as_ref().map_or(0, |span| span.start);
                    let numeric_spelling = || {
                        span.filter(|span| !span.is_empty())
                            .and_then(|span| self.source.get(span))
                            .map(Box::<str>::from)
                            .ok_or_else(|| self.at(offset))
                    };
                    let value = match item {
                        Item::None => continue,
                        Item::Table(table) => {
                            BuildNode::queue_table(&mut pending, offset, table.into_iter());
                            continue;
                        }
                        Item::ArrayOfTables(tables) => {
                            BuildNode::queue_array(
                                &mut pending,
                                offset,
                                tables.into_iter().map(Item::Table),
                            );
                            continue;
                        }
                        Item::Value(Value::Array(values)) => {
                            BuildNode::queue_array(
                                &mut pending,
                                offset,
                                values.into_iter().map(Item::Value),
                            );
                            continue;
                        }
                        Item::Value(Value::InlineTable(table)) => {
                            BuildNode::queue_table(
                                &mut pending,
                                offset,
                                table
                                    .into_iter()
                                    .map(|(key, value)| (key, Item::Value(value))),
                            );
                            continue;
                        }
                        Item::Value(Value::String(value)) => TomlValue::String(value.into_value()),
                        Item::Value(Value::Integer(value)) => TomlValue::Integer {
                            value: value.into_value(),
                            spelling: numeric_spelling()?,
                        },
                        Item::Value(Value::Float(value)) => TomlValue::Float {
                            value: value.into_value(),
                            spelling: numeric_spelling()?,
                        },
                        Item::Value(Value::Boolean(value)) => {
                            TomlValue::Boolean(value.into_value())
                        }
                        Item::Value(Value::Datetime(value)) => {
                            TomlValue::Datetime(value.into_value())
                        }
                    };
                    (offset, value)
                }
            };
            nodes.push(self.node(offset, value));
        }
        Ok(TomlTable::ordered(
            root_keys.into_iter().zip(nodes.into_iter().rev()).collect(),
        ))
    }

    fn node(&self, mut offset: usize, value: TomlValue) -> TomlNode {
        if let TomlValue::Table(table) = &value
            && let Some((_, first)) = table.iter().next()
        {
            offset = offset.min(first.position.byte_offset);
        }
        TomlNode {
            position: self.at(offset),
            value,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    const SECRET: &str = "config-secret-sentinel";

    #[test]
    fn malformed_secret_line_is_redacted() {
        let source = format!("auth.proxySecret = \"{SECRET}\" invalid\n");
        let error = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap_err();
        assert_redacted(&error);
        assert!(error.source().is_none());
        assert!(matches!(error, TomlParseError::Syntax { .. }));
    }

    #[test]
    fn tree_and_nested_values_redact_keys_and_values() {
        let source = format!("auth = {{ \"{SECRET}\" = [{{ proxySecret = \"{SECRET}\" }}] }}\n");
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let auth = tree.root().get("auth").unwrap();
        let TomlValue::Table(table) = auth.value() else {
            panic!("expected an inline table");
        };
        let array = table.get(SECRET).unwrap();
        let TomlValue::Array(entries) = array.value() else {
            panic!("expected an array");
        };
        let TomlValue::Table(entry) = entries[0].value() else {
            panic!("expected a table in the array");
        };
        let value = entry.get("proxySecret").unwrap().value();
        assert!(matches!(value, TomlValue::String(secret) if secret == SECRET));

        for formatted in [
            tree.to_string(),
            format!("{tree:#?}"),
            format!("{table:?}"),
            format!("{array:?}"),
            format!("{value:?}"),
        ] {
            assert!(
                !formatted.contains(SECRET),
                "tree formatting quoted the secret"
            );
        }
    }

    #[test]
    fn strings_and_keys_are_literal_and_directives_are_syntax_errors() {
        let source = r#"
name = "elsewhere"
include = "another.toml"
same_file = "${name}"
environment = '${?PLAINBASE_PROXY_SECRET}'
labels = { "docs.v1" = "Text" }
dotted.key = "Other"
"#;
        let path = Path::new("plainbase.toml");
        let tree = TomlTree::parse(path, source.as_bytes()).unwrap();
        let root = tree.root();
        for (key, expected) in [
            ("include", "another.toml"),
            ("same_file", "${name}"),
            ("environment", "${?PLAINBASE_PROXY_SECRET}"),
        ] {
            assert!(
                matches!(root.get(key).unwrap().value(), TomlValue::String(value) if value == expected)
            );
        }
        let TomlValue::Table(labels) = root.get("labels").unwrap().value() else {
            panic!("expected labels table");
        };
        assert!(labels.get("docs.v1").is_some());
        assert!(labels.get("docs").is_none());
        assert!(root.get("dotted.key").is_none());
        let TomlValue::Table(dotted) = root.get("dotted").unwrap().value() else {
            panic!("expected dotted table");
        };
        assert!(dotted.get("key").is_some());
        for invalid in [r#"include "another.toml""#, "name = ${key}"] {
            assert!(matches!(
                TomlTree::parse(path, invalid.as_bytes()),
                Err(TomlParseError::Syntax { .. })
            ));
        }
    }

    #[test]
    fn tables_keep_first_appearance_order_even_when_declared_explicitly_later() {
        let source = r#"[roots.zulu.folderLabels]
"z.v1" = "Z"
"a.v1" = "A"
[roots.alpha]
[roots.zulu]
path = "/zulu"
"#;
        let tree = TomlTree::parse(Path::new("roots.toml"), source.as_bytes()).unwrap();
        let TomlValue::Table(roots) = tree.root().get("roots").unwrap().value() else {
            panic!("expected roots table");
        };
        assert_eq!(
            roots.iter().map(|(key, _)| key).collect::<Vec<_>>(),
            ["zulu", "alpha"]
        );
        let zulu = roots.get("zulu").unwrap();
        assert_eq!(
            zulu.position(),
            TomlPosition {
                byte_offset: 0,
                line: 1,
                column: 1
            }
        );
        let TomlValue::Table(zulu) = zulu.value() else {
            panic!("expected root table");
        };
        let TomlValue::Table(labels) = zulu.get("folderLabels").unwrap().value() else {
            panic!("expected folder labels table");
        };
        assert_eq!(string_entries(labels), [("z.v1", "Z"), ("a.v1", "A")]);
    }

    #[test]
    fn every_declaration_spelling_keeps_first_appearance_order() {
        let source = r#"[b.x]
v = 1
[c]
[b]
w = 2
[[t]]
n = 1
[d]
z.second = "2"
z.first = "1"
i = { second = "2", first = "1" }
[[t]]
n = 2
"#;
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let root = tree.root();
        assert_eq!(keys(root), ["b", "c", "t", "d"]);
        assert_eq!(keys(child(root, "b")), ["x", "w"]);
        let d = child(root, "d");
        assert_eq!(keys(d), ["z", "i"]);
        for spelling in ["z", "i"] {
            assert_eq!(
                string_entries(child(d, spelling)),
                [("second", "2"), ("first", "1")]
            );
        }
        let TomlValue::Array(members) = root.get("t").unwrap().value() else {
            panic!("expected an array of tables");
        };
        let numbers: Vec<_> = members
            .iter()
            .map(|member| {
                let TomlValue::Table(member) = member.value() else {
                    panic!("expected an array member table");
                };
                member.get("n").unwrap().value().numeric_spelling().unwrap()
            })
            .collect();
        assert_eq!(numbers, ["1", "2"]);
    }

    fn keys(table: &TomlTable) -> Vec<&str> {
        table.iter().map(|(key, _)| key).collect()
    }

    fn child<'a>(table: &'a TomlTable, key: &str) -> &'a TomlTable {
        let TomlValue::Table(child) = table.get(key).unwrap().value() else {
            panic!("expected a table at {key}");
        };
        child
    }

    fn string_entries(table: &TomlTable) -> Vec<(&str, &str)> {
        table
            .iter()
            .map(|(key, node)| {
                let TomlValue::String(value) = node.value() else {
                    panic!("expected a string at {key}");
                };
                (key, value.as_str())
            })
            .collect()
    }

    #[test]
    fn native_toml_types_and_array_order_are_preserved() {
        let source = r#"values = [0x2a, -1.25, false, 1979-05-27T07:32:00Z]
[[items]]
name = "first"
[[items]]
name = "second"
"#;
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let TomlValue::Array(values) = tree.root().get("values").unwrap().value() else {
            panic!("expected an array of values");
        };
        assert_eq!(values.len(), 4);
        assert!(matches!(
            values[0].value(),
            TomlValue::Integer { value: 42, .. }
        ));
        assert!(matches!(
            values[1].value(),
            TomlValue::Float { value: -1.25, .. }
        ));
        assert!(matches!(values[2].value(), TomlValue::Boolean(false)));
        assert!(matches!(values[3].value(), TomlValue::Datetime(_)));

        let TomlValue::Array(items) = tree.root().get("items").unwrap().value() else {
            panic!("expected an array of tables");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].position().line, 2);
        assert_eq!(items[1].position().line, 4);
        for (item, name) in items.iter().zip(["first", "second"]) {
            let TomlValue::Table(item) = item.value() else {
                panic!("expected an array member table");
            };
            assert!(
                matches!(item.get("name").unwrap().value(), TomlValue::String(value) if value == name)
            );
        }
    }

    #[test]
    fn integer_spellings_survive_parsing() {
        let source = "\"é\" = 0x1  # original token\r\n\
                      values = [1, -0 , 0, 1_000, 8_080, { value = 0x1F90 }]";
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let numbers: Vec<_> = numeric_nodes(&tree)
            .map(|node| {
                let value = node.value();
                let TomlValue::Integer { value: parsed, .. } = value else {
                    panic!("expected an integer");
                };
                (value.numeric_spelling().unwrap(), *parsed)
            })
            .collect();
        assert_eq!(
            numbers,
            [
                ("0x1", 1),
                ("1", 1),
                ("-0", 0),
                ("0", 0),
                ("1_000", 1000),
                ("8_080", 8080),
                ("0x1F90", 8080),
            ]
        );
    }

    #[test]
    fn float_spellings_survive_parsing() {
        let source = "\"é\" = 2024.10  # original token\r\n\
                      values = [1.0 , 1.00, 1e0, 1.10, 1e3, { value = +inf }]";
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let numbers: Vec<_> = numeric_nodes(&tree)
            .map(|node| {
                let value = node.value();
                let TomlValue::Float { value: parsed, .. } = value else {
                    panic!("expected a float");
                };
                (value.numeric_spelling().unwrap(), *parsed)
            })
            .collect();
        assert_eq!(
            numbers,
            [
                ("2024.10", 2024.1),
                ("1.0", 1.0),
                ("1.00", 1.0),
                ("1e0", 1.0),
                ("1.10", 1.1),
                ("1e3", 1000.0),
                ("+inf", f64::INFINITY),
            ]
        );
    }

    fn numeric_nodes(tree: &TomlTree) -> impl Iterator<Item = &TomlNode> {
        let root = tree.root();
        let TomlValue::Array(values) = root.get("values").unwrap().value() else {
            panic!("expected an array");
        };
        let (last, elements) = values.split_last().unwrap();
        let TomlValue::Table(table) = last.value() else {
            panic!("expected an inline table");
        };
        std::iter::once(root.get("é").unwrap())
            .chain(elements)
            .chain(table.get("value"))
    }

    #[test]
    fn numeric_spellings_are_redacted_in_formatting() {
        let path = Path::new("plainbase.toml");
        let source = "\"é\" = 0x13579bdf\nvalues = [4_321, { value = 2468.001200 }]";
        let tree = TomlTree::parse(path, source.as_bytes()).unwrap();
        for node in numeric_nodes(&tree) {
            assert_eq!(format!("{:?}", node.value()), "TomlValue { .. }");
        }
        let error = TomlTree::parse(path, b"values = [0x13579bdf, 2468.001200oops]").unwrap_err();
        assert!(matches!(error, TomlParseError::Syntax { .. }));
        assert!(error.source().is_none());
        for formatted in [
            tree.to_string(),
            format!("{tree:#?}"),
            format!("{:?}", tree.root()),
            error.to_string(),
            format!("{error:#?}"),
        ]
        .into_iter()
        .chain(numeric_nodes(&tree).map(|node| format!("{node:?}")))
        {
            for spelling in ["0x13579bdf", "4_321", "2468.001200"] {
                assert!(!formatted.contains(spelling), "formatting quoted a number");
            }
        }
    }

    #[test]
    fn preserves_origin_and_positions_across_crlf_and_unicode() {
        let path = Path::new("/data/plainbase.toml");
        let source = "# provenance\r\n\"é🙂\" = \"literal\"\r\n";
        let tree = TomlTree::parse(path, source.as_bytes()).unwrap();
        assert_eq!(tree.origin(), path);
        assert_eq!(
            tree.root().get("é🙂").unwrap().position(),
            TomlPosition {
                byte_offset: 25,
                line: 2,
                column: 8
            },
        );
        let invalid = "# provenance\r\n\"é🙂\" = !";
        let error = TomlTree::parse(path, invalid.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 25, line: 2, column: 8 } }
                if origin == path
        ));
        assert_eq!(error.to_string(), "/data/plainbase.toml:2:8: invalid TOML");
    }

    #[test]
    fn overlong_dotted_keys_report_the_offending_segment() {
        let path = Path::new("plainbase.toml");
        let key = "part.".repeat(80);
        // Each prefix ends its last key with a different terminator, so the count must restart
        // after `=`, after `]` and after `]]`.
        for prefix in [
            "# heading\n\n[a.b]\nc.d = 1\n",
            "# heading\n\nc.d = 1\n[a.b]\n",
            "# heading\n\nc.d = 1\n[[a.b]]\n",
        ] {
            for (before, after) in [
                ("", " = 1"),
                ("table = { ", " = 1 }"),
                ("[[", "]]"),
                ("[", "]"),
            ] {
                let source = format!("{prefix}{before}{key}extra{after}");
                let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
                let expected = TomlPosition {
                    byte_offset: prefix.len() + before.len() + key.len(),
                    line: 5,
                    column: before.len() + key.len() + 1,
                };
                let TomlParseError::Syntax { position, .. } = error else {
                    panic!("expected a syntax error");
                };
                assert_eq!(position, expected, "{prefix:?} then {before:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_origin_uses_jvm_replacement_boundaries() {
        use std::os::unix::ffi::OsStrExt;

        let path = Path::new(std::ffi::OsStr::from_bytes(b"\xed\xa0\x80/plainbase.toml"));
        let tree = TomlTree::parse(path, b"").unwrap();
        assert_eq!(
            tree.to_string(),
            "TOML configuration from \u{fffd}/plainbase.toml"
        );
        let error = TomlTree::parse(path, b"a = !").unwrap_err();
        assert_eq!(
            error.to_string(),
            "\u{fffd}/plainbase.toml:1:5: invalid TOML"
        );
        let error = TomlTree::parse(path, b"\xff").unwrap_err();
        assert_eq!(
            error.to_string(),
            "\u{fffd}/plainbase.toml:1:1: invalid UTF-8 at byte 0"
        );
    }

    #[test]
    fn spawn_error_leaves_the_os_error_to_the_source_chain() {
        let error = TomlParseError::Spawn {
            path: PathBuf::from("plainbase.toml"),
            source: io::Error::other("thread unavailable"),
        };
        assert_eq!(
            error.to_string(),
            "plainbase.toml: could not start TOML parser thread"
        );
        assert_eq!(error.source().unwrap().to_string(), "thread unavailable");
    }

    #[test]
    fn leading_bom_does_not_count_toward_the_error_column() {
        let source = "\u{feff}a = !";
        let error = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap_err();
        let TomlParseError::Syntax { position, .. } = error else {
            panic!("expected a syntax error");
        };
        assert_eq!(
            position,
            TomlPosition {
                byte_offset: 7,
                line: 1,
                column: 5
            }
        );
    }

    #[test]
    fn large_inline_array_keeps_the_last_unicode_column() {
        let source = format!(r#"values = ["é🙂", {}9]"#, "0, ".repeat(99_998));
        let tree = TomlTree::parse(Path::new("plainbase.toml"), source.as_bytes()).unwrap();
        let TomlValue::Array(values) = tree.root().get("values").unwrap().value() else {
            panic!("expected an array of values");
        };
        assert_eq!(values.len(), 100_000);
        assert_eq!(
            values.last().unwrap().position(),
            TomlPosition {
                byte_offset: 300_014,
                line: 1,
                column: 300_011,
            },
        );
    }

    #[test]
    fn invalid_utf8_keeps_the_original_byte_offset_and_redacts_input() {
        let path = Path::new("roots.toml");
        let prefix = format!("# {SECRET}\r\n#é🙂");
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.push(0xff);
        let error = TomlTree::parse(path, &bytes).unwrap_err();
        let offset = prefix.len();
        assert!(matches!(
            &error,
            TomlParseError::InvalidUtf8 { path: origin, position: TomlPosition { byte_offset, line: 2, column: 4 } }
                if origin == path && *byte_offset == offset
        ));
        assert_eq!(
            error.to_string(),
            format!("roots.toml:2:4: invalid UTF-8 at byte {offset}")
        );
        // A byte buffer would print as decimal numbers, which a search for the sentinel text cannot see.
        assert_eq!(
            format!("{error:?}"),
            format!(
                "InvalidUtf8 {{ path: \"roots.toml\", position: TomlPosition {{ byte_offset: {offset}, line: 2, column: 4 }} }}"
            )
        );
        assert_redacted(&error);
        assert!(error.source().is_none());
    }

    #[test]
    fn empty_document_has_no_entries() {
        let tree = TomlTree::parse(Path::new("roots.toml"), b"").unwrap();
        assert_eq!(tree.root().iter().len(), 0);
    }

    #[test]
    fn malformed_inline_table_before_deep_arrays_returns_syntax() {
        assert_malformed_nesting_returns_first_error(10_000);
    }

    #[test]
    fn malformed_inline_table_before_very_deep_arrays_returns_syntax() {
        assert_malformed_nesting_returns_first_error(1_000_000);
    }

    fn assert_malformed_nesting_returns_first_error(repetitions: usize) {
        let path = Path::new("plainbase.toml");
        let source = format!(
            "a = {{{}}}\nb = {}",
            "{}".repeat(repetitions),
            "[".repeat(repetitions)
        );
        let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 5, line: 1, column: 6 } }
                if origin == path
        ));
        assert_eq!(error.to_string(), "plainbase.toml:1:6: invalid TOML");
        assert!(error.source().is_none());
    }

    #[test]
    fn malformed_inline_table_before_very_deep_inline_tables_returns_syntax() {
        let path = Path::new("plainbase.toml");
        let source = format!(
            "a = {{{}}}\nb = {}",
            "{}".repeat(1_000_000),
            "{ v = ".repeat(1_000_000)
        );
        let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 5, line: 1, column: 6 } }
                if origin == path
        ));
        assert_eq!(error.to_string(), "plainbase.toml:1:6: invalid TOML");
        assert!(error.source().is_none());
    }

    #[test]
    fn very_deep_arrays_report_the_first_open_past_the_limit() {
        let path = Path::new("plainbase.toml");
        let source = format!("a = {}", "[".repeat(1_000_000));
        let error = TomlTree::parse(path, source.as_bytes()).unwrap_err();
        assert!(matches!(
            &error,
            TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset: 84, line: 1, column: 85 } }
                if origin == path
        ));
    }

    #[test]
    fn value_nesting_matches_the_parser_limit() {
        let path = Path::new("plainbase.toml");
        for (open, close) in [("[", "]"), ("{ value = ", "}")] {
            let nested = |depth| format!("a = {}0{}", open.repeat(depth), close.repeat(depth));
            assert!(TomlTree::parse(path, nested(80).as_bytes()).is_ok());

            let error = TomlTree::parse(path, nested(81).as_bytes()).unwrap_err();
            let offset = 4 + 80 * open.len();
            assert!(matches!(
                &error,
                TomlParseError::Syntax { path: origin, position: TomlPosition { byte_offset, line: 1, column } }
                    if origin == path && *byte_offset == offset && *column == offset + 1
            ));
        }
    }

    #[test]
    fn deep_toml_parses_or_returns_redacted_syntax_on_a_small_stack() {
        thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let path = Path::new("plainbase.toml");
                // A header and a key of `segments` segments, then `layers` inline tables keyed the same way.
                let document = |layers: usize, segments: usize| {
                    let dotted = format!("{}leaf", "node.".repeat(segments - 1));
                    let layer = format!("{{ {dotted} = ");
                    let source = format!(
                        "[{dotted}]\n{dotted} = {}\"{SECRET}\"{}",
                        layer.repeat(layers),
                        "}".repeat(layers)
                    );
                    (dotted, source)
                };
                // The most `Document::parse` accepts: 80 nested values, each key 80 segments long.
                let depth = 80;
                let (dotted, source) = document(depth, 80);
                let tree = TomlTree::parse(path, source.as_bytes()).unwrap();
                let mut table = tree.root();
                let mut keys = std::iter::repeat_n(dotted.as_str(), depth + 2)
                    .flat_map(|path| path.split('.'))
                    .peekable();
                while let Some(key) = keys.next() {
                    let node = table.get(key).unwrap();
                    if keys.peek().is_none() {
                        assert!(matches!(node.value(), TomlValue::String(value) if value == SECRET));
                    } else {
                        let TomlValue::Table(child) = node.value() else {
                            panic!("expected a dotted table");
                        };
                        table = child;
                    }
                }
                drop(tree);

                for (case, invalid) in [
                    ("one nested value past the limit", document(depth + 1, 80).1),
                    ("one key segment past the limit", document(depth, 81).1),
                    ("late unterminated string", format!("{source}\nlate = \"{SECRET}")),
                    ("trailing junk", format!("{source} invalid")),
                    ("unclosed inline table", source.strip_suffix('}').unwrap().to_owned()),
                ] {
                    let error = TomlTree::parse(path, invalid.as_bytes()).expect_err(case);
                    assert_redacted(&error);
                    assert!(
                        matches!(&error, TomlParseError::Syntax { path: origin, .. } if origin == path),
                        "expected a syntax error for {case}"
                    );
                }
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn assert_redacted(error: &(dyn Error + 'static)) {
        let mut cause = Some(error);
        while let Some(error) = cause {
            assert!(
                !error.to_string().contains(SECRET),
                "Display quoted the secret"
            );
            assert!(
                !format!("{error:?}").contains(SECRET),
                "Debug quoted the secret"
            );
            cause = error.source();
        }
    }
}
