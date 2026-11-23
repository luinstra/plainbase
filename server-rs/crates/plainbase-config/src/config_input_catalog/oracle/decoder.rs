//! Frozen results from Typesafe Config getters and the JVM configuration decoder.

use super::{decode_hex, optional_hex};
use crate::ThemeRejectionReason;

/// The JVM operation whose typed result the Rust decoder can compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    GetString,
    GetInt,
    GetLong,
    GetStringList,
    HasPath,
    GetIsNull,
    ValueType,
    Decode,
}

/// The type the JVM reports before any conversion by a getter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    Boolean,
    List,
    Null,
    Number,
    Object,
    String,
}

/// A rejected theme parent or leaf, with its original type when Kotlin reports it.
#[derive(Debug, PartialEq, Eq)]
pub struct ThemeRejection {
    pub path: String,
    pub reason: ThemeRejectionReason,
    pub value_type: Option<ValueType>,
}

/// Successful values retain the JVM result type and the order of list elements and theme rejections.
#[derive(Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Int(i32),
    Long(i64),
    Bool(bool),
    StringList(Vec<String>),
    Type(ValueType),
    Theme {
        light: Option<String>,
        dark: Option<String>,
        rejections: Vec<ThemeRejection>,
    },
    /// Pairs follow the JVM's hash order, which carries no meaning. Compare labels as a map.
    Labels(Vec<(String, String)>),
}

/// The exact JVM exception, including the origin and path in its message where present.
#[derive(Debug, PartialEq, Eq)]
pub struct JvmError {
    pub class: String,
    pub message: String,
}

/// One synthetic getter or full-decoder call for comparison with the Rust decoder.
#[derive(Debug, PartialEq, Eq)]
pub struct Case {
    pub category: &'static str,
    pub id: &'static str,
    pub operation: Operation,
    pub path: &'static str,
    pub hocon: String,
    /// The explicit override, if any. Full JVM decodes also use DATA_DIR=/state and cwd /invocation.
    pub env: Option<(&'static str, String)>,
    pub expected: Result<Value, JvmError>,
}

/// Loads the frozen JVM cases. The corpus contains only synthetic inputs.
pub fn cases() -> Vec<Case> {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config-decoder/jvm.tsv"
    ))
    .split_terminator('\n')
    .map(|line| {
        let columns: Vec<_> = line.split('\t').collect();
        let [
            category,
            id,
            operation,
            path,
            hocon,
            env_name,
            env_value,
            tag,
            fields @ ..,
        ] = columns.as_slice()
        else {
            panic!("malformed JVM oracle row");
        };
        let env = match (*env_name, optional_hex(env_value)) {
            ("-", None) => None,
            (name, Some(value)) if name != "-" => Some((name, value)),
            _ => panic!("incomplete environment override in {id}"),
        };
        Case {
            category,
            id,
            operation: parse_operation(operation),
            path,
            hocon: decode_hex(hocon),
            env,
            expected: parse_result(tag, fields),
        }
    })
    .collect()
}

/// One approved departure to apply separately when checking JVM parity against TOML.
#[derive(Debug, PartialEq, Eq)]
pub struct Correction {
    pub kind: &'static str,
    pub jvm_case: &'static str,
    pub ruling: &'static str,
    pub toml: &'static str,
    pub expected: &'static str,
}

/// Loads the separately specified TOML corrections and their JVM witnesses.
pub fn corrections() -> Vec<Correction> {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config-decoder/corrections.tsv"
    ))
    .split_terminator('\n')
    .filter(|line| !line.starts_with('#'))
    .map(|line| {
        let columns: Vec<_> = line.split('\t').collect();
        let [kind, jvm_case, ruling, toml, expected] = columns.as_slice() else {
            panic!("malformed TOML correction row");
        };
        Correction {
            kind,
            jvm_case,
            ruling,
            toml,
            expected,
        }
    })
    .collect()
}

fn parse_operation(operation: &str) -> Operation {
    match operation {
        "getString" => Operation::GetString,
        "getInt" => Operation::GetInt,
        "getLong" => Operation::GetLong,
        "getStringList" => Operation::GetStringList,
        "hasPath" => Operation::HasPath,
        "getIsNull" => Operation::GetIsNull,
        "valueType" => Operation::ValueType,
        "decode" => Operation::Decode,
        _ => panic!("unknown JVM oracle operation {operation}"),
    }
}

fn parse_type(value_type: &str) -> ValueType {
    match value_type {
        "BOOLEAN" => ValueType::Boolean,
        "LIST" => ValueType::List,
        "NULL" => ValueType::Null,
        "NUMBER" => ValueType::Number,
        "OBJECT" => ValueType::Object,
        "STRING" => ValueType::String,
        _ => panic!("unknown JVM oracle type {value_type}"),
    }
}

fn parse_result(tag: &str, fields: &[&str]) -> Result<Value, JvmError> {
    let value = match (tag, fields) {
        ("error", [class, message]) => {
            return Err(JvmError {
                class: decode_hex(class),
                message: decode_hex(message),
            });
        }
        ("text", [text]) => Value::Text(decode_hex(text)),
        ("int", [int]) => Value::Int(int.parse().unwrap()),
        ("long", [long]) => Value::Long(long.parse().unwrap()),
        ("bool", [flag]) => Value::Bool(flag.parse().unwrap()),
        ("type", [value_type]) => Value::Type(parse_type(value_type)),
        ("list", members) => {
            Value::StringList(members.iter().map(|member| decode_hex(member)).collect())
        }
        ("labels", entries) => {
            let (pairs, remainder) = entries.as_chunks::<2>();
            assert!(remainder.is_empty(), "incomplete label entry");
            Value::Labels(
                pairs
                    .iter()
                    .map(|[path, label]| (decode_hex(path), decode_hex(label)))
                    .collect(),
            )
        }
        ("theme", [light, dark, rejections @ ..]) => {
            let (triples, remainder) = rejections.as_chunks::<3>();
            assert!(remainder.is_empty(), "incomplete theme rejection");
            Value::Theme {
                light: optional_hex(light),
                dark: optional_hex(dark),
                rejections: triples
                    .iter()
                    .map(|[path, reason, value_type]| ThemeRejection {
                        path: decode_hex(path),
                        reason: match *reason {
                            "NOT_A_BLOCK" => ThemeRejectionReason::NotABlock,
                            "NULL" => ThemeRejectionReason::Null,
                            "NOT_A_STRING" => ThemeRejectionReason::NotAString,
                            "BLANK" => ThemeRejectionReason::Blank,
                            "NOT_A_LEAF" => ThemeRejectionReason::NotALeaf,
                            "OVERRIDE_NAME" => ThemeRejectionReason::OverrideName,
                            _ => panic!("unknown JVM theme rejection {reason}"),
                        },
                        value_type: (*value_type != "-").then(|| parse_type(value_type)),
                    })
                    .collect(),
            }
        }
        _ => panic!("malformed JVM oracle result {tag}"),
    };
    Ok(value)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use crate::{TomlParseError, TomlTree, TomlValue};

    use super::*;

    fn case<'a>(cases: &'a [Case], id: &str) -> &'a Case {
        cases.iter().find(|case| case.id == id).unwrap()
    }

    #[test]
    fn oracle_loads_every_case_category() {
        let cases = cases();
        assert_eq!(cases.len(), 159);
        assert_eq!(
            cases
                .iter()
                .map(|case| case.id)
                .collect::<BTreeSet<_>>()
                .len(),
            cases.len()
        );
        let categories = cases
            .iter()
            .map(|case| case.category)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            categories,
            BTreeSet::from([
                "boolean",
                "exponent",
                "fraction",
                "labels",
                "list",
                "missing",
                "native",
                "null",
                "object",
                "overflow",
                "paired-errors",
                "path",
                "quoted",
                "shadowing",
                "sign",
                "spelling",
                "theme",
                "toml-types",
                "whitespace",
                "width",
            ])
        );
        for category in ["shadowing", "paired-errors"] {
            assert!(
                cases
                    .iter()
                    .filter(|case| case.category == category)
                    .all(|case| {
                        case.operation == Operation::Decode
                            && case.env.is_some()
                            && !case.hocon.is_empty()
                    })
            );
        }
    }

    #[test]
    fn each_successful_getter_has_its_declared_result_type() {
        for case in cases() {
            let Ok(value) = case.expected else {
                continue;
            };
            assert!(
                matches!(
                    (case.operation, value),
                    (Operation::GetString, Value::Text(_))
                        | (Operation::GetInt, Value::Int(_))
                        | (Operation::GetLong, Value::Long(_))
                        | (Operation::GetStringList, Value::StringList(_))
                        | (Operation::HasPath | Operation::GetIsNull, Value::Bool(_))
                        | (Operation::ValueType, Value::Type(_))
                        | (Operation::Decode, _)
                ),
                "{}",
                case.id,
            );
        }
    }

    #[test]
    fn get_int_coerces_quoted_numbers_and_refuses_nonnumeric_strings() {
        let cases = cases();
        let quoted = case(&cases, "int-quoted");
        let nonnumeric = case(&cases, "int-not-an-integer");
        assert_eq!(quoted.operation, Operation::GetInt);
        assert_eq!(nonnumeric.operation, Operation::GetInt);
        assert_eq!(
            [&quoted.expected, &nonnumeric.expected],
            [
                &Ok(Value::Int(8080)),
                &Err(JvmError {
                    class: "com.typesafe.config.ConfigException$WrongType".into(),
                    message: "plainbase.conf: 1: value has type STRING rather than NUMBER".into(),
                }),
            ]
        );
    }

    #[test]
    fn toml_date_and_time_corrections_cover_each_native_type() {
        let cases = cases();
        let corrections = corrections();
        let dates = corrections
            .iter()
            .filter(|entry| entry.expected == "reject-datetime")
            .collect::<Vec<_>>();
        assert_eq!(dates.len(), 4);
        let kinds = dates
            .iter()
            .map(|entry| entry.kind)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            kinds,
            BTreeSet::from([
                "local-date",
                "local-time",
                "local-datetime",
                "offset-datetime"
            ])
        );
        for entry in dates {
            assert_eq!(
                entry.ruling,
                "W3-3: refuse TOML-only types where a value is expected"
            );
            let jvm = case(&cases, entry.jvm_case);
            let tree = TomlTree::parse(Path::new("oracle.toml"), entry.toml.as_bytes()).unwrap();
            let TomlValue::Datetime(datetime) = tree.root().get(jvm.path).unwrap().value() else {
                panic!("{} should parse as a TOML date or time", entry.kind);
            };
            let parts = (
                datetime.date.is_some(),
                datetime.time.is_some(),
                datetime.offset.is_some(),
            );
            assert_eq!(
                parts,
                match entry.kind {
                    "local-date" => (true, false, false),
                    "local-time" => (false, true, false),
                    "local-datetime" => (true, true, false),
                    "offset-datetime" => (true, true, true),
                    _ => unreachable!(),
                }
            );
            let (_, spelling) = entry.toml.split_once(" = ").unwrap();
            assert_eq!(jvm.expected, Ok(Value::Text(spelling.to_owned())));
        }
    }

    #[test]
    fn explicit_hocon_null_has_no_toml_literal() {
        let cases = cases();
        let corrections = corrections();
        assert_eq!(corrections.len(), 6);
        let entry = corrections
            .iter()
            .find(|entry| entry.kind == "explicit-null")
            .unwrap();
        assert_eq!(entry.expected, "no-null-literal");
        assert_eq!(entry.ruling, "TOML has no null literal");
        let null = case(&cases, entry.jvm_case);
        assert_eq!(null.operation, Operation::GetIsNull);
        assert_eq!(null.expected, Ok(Value::Bool(true)));
        let missing = case(&cases, "getIsNull-missing");
        assert_eq!(
            missing.expected.as_ref().unwrap_err().class,
            "com.typesafe.config.ConfigException$Missing"
        );
        let origin = Path::new("oracle.toml");
        assert!(matches!(
            TomlTree::parse(origin, entry.toml.as_bytes()),
            Err(TomlParseError::Syntax { .. })
        ));
        let absent = TomlTree::parse(origin, missing.hocon.as_bytes()).unwrap();
        assert!(absent.root().get(null.path).is_none());
        let quoted = case(&cases, "string-quoted-null");
        let tree = TomlTree::parse(origin, quoted.hocon.as_bytes()).unwrap();
        let TomlValue::String(text) = tree.root().get(null.path).unwrap().value() else {
            panic!("quoted null should parse as text");
        };
        assert_eq!(quoted.expected, Ok(Value::Text(text.clone())));
    }

    #[test]
    fn toml_label_order_correction_preserves_first_invalid_entry() {
        let cases = cases();
        let corrections = corrections();
        let entry = corrections
            .iter()
            .find(|entry| entry.kind == "label-file-order")
            .unwrap();
        assert_eq!(entry.ruling, "W3-4: check folder labels in file order");
        let jvm = case(&cases, entry.jvm_case);
        assert_eq!(
            jvm.expected.as_ref().unwrap_err().message,
            "roots.docs.folderLabels.a must not be blank"
        );
        let tree = TomlTree::parse(Path::new("oracle.toml"), entry.toml.as_bytes()).unwrap();
        let mut table = tree.root();
        for segment in jvm.path.split('.') {
            let TomlValue::Table(child) = table.get(segment).unwrap().value() else {
                panic!("{segment} should parse as a table");
            };
            table = child;
        }
        let mut labels = table.iter();
        let (first_key, first_value) = labels.next().unwrap();
        assert!(matches!(first_value.value(), TomlValue::Integer { .. }));
        let (second_key, second_value) = labels.next().unwrap();
        assert!(matches!(second_value.value(), TomlValue::String(text) if text == " "));
        assert_eq!((first_key, second_key), ("z", "a"));
        assert_eq!(
            entry.expected,
            format!("{}.{first_key} must be a string", jvm.path)
        );
    }
}
