//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/RestJson.kt`.
//!
//! Kotlin's `RestJson` sets `explicitNulls` and `encodeDefaults`: a nullable field stays present as `null` and a
//! defaulted field is always written. Response DTOs therefore derive only `Serialize`, with no `skip_serializing_if`,
//! their declaration order as the wire key order, and each Kotlin default either filled by a constructor or stated at
//! every construction; serde_json's compact writer already matches kotlinx's bytes for strings, integers and booleans.
//! No response DTO derives `Deserialize`: production only encodes them.
//!
//! Requests are decoded by the one table-driven decoder below, not by serde, because kotlinx's acceptance differs from
//! serde's in ways that reach stored bytes. Each request DTO is a [`RequestField`] table, and every decoded value is a
//! [`JsonText`] (UTF-16), so an unpaired surrogate survives decoding and each route decides how Kotlin's later use of
//! that field treats it. There are two entry points with different acceptance, as in Kotlin:
//! - [`decode_rest`], `RestJson.decodeFromString`: a streaming reader over the body text;
//! - [`decode_mcp`], `RestJson.decodeFromJsonElement`: a walk over an already-built tree.
//!
//! Only string fields are built, because no request DTO has another kind. The rules for other kinds, for the day a
//! request DTO gains one:
//! - A nullable field with no Kotlin default refuses when absent (`MissingFieldException`), unlike `String? = null`.
//!   Observed with kotlinx 1.11.0.
//! - Int, Long and Boolean fields accept a quoted value (`"0"`, `"true"`) although `isLenient` is false. Observed with
//!   kotlinx 1.11.0 for numbers.
//! - Not run against the JVM, reported by reading the 1.11.0 bytecode, so a corpus must settle them before they are
//!   built: booleans match case-insensitively; integral exponent forms decode; `1e` and integers past `u64` decode to
//!   wrong values instead of refusing; an enum needs its exact quoted serial name; a list or nested class decodes
//!   recursively under these same rules, a nested class refusing unknown keys too.

use crate::json_tree::{Reader, is_delimiter};
use crate::{JsonText, JsonTree};

const QUOTE: u16 = 0x22;
const COMMA: u16 = 0x2c;
const COLON: u16 = 0x3a;
const CLOSE_BRACKET: u16 = 0x5d;
const OPEN_BRACE: u16 = 0x7b;
const CLOSE_BRACE: u16 = 0x7d;
const NULL: [u16; 4] = [0x6e, 0x75, 0x6c, 0x6c];

/// How a request DTO's string field decodes: Kotlin `String`, `String? = null`, or `String = ""`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldKind {
    /// Must be present as a quoted string.
    Required,
    /// A quoted string or `null`; absent means `null`.
    NullableDefaultNull,
    /// A quoted string; absent means the empty string.
    DefaultEmpty,
}

/// One field of a request DTO's table: its wire name and how it decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestField {
    pub name: &'static str,
    pub kind: FieldKind,
}

impl RequestField {
    pub const fn required(name: &'static str) -> Self {
        Self {
            name,
            kind: FieldKind::Required,
        }
    }

    pub const fn nullable(name: &'static str) -> Self {
        Self {
            name,
            kind: FieldKind::NullableDefaultNull,
        }
    }

    pub const fn default_empty(name: &'static str) -> Self {
        Self {
            name,
            kind: FieldKind::DefaultEmpty,
        }
    }
}

/// A request DTO the decoder can build: Kotlin's generated `serializer()` for a request class.
///
/// Implementations are limited to the DTOs whose field tables and reads are tested in this crate.
pub trait RequestDto: sealed::Sealed + Sized {
    /// The fields in Kotlin declaration order.
    const FIELDS: &'static [RequestField];

    fn from_fields(fields: DecodedFields) -> Self;
}

mod sealed {
    use crate::ProposeChangeRequest;
    use crate::rest::{
        ChangePasswordRequest, CreatePageRequest, CreateUserRequest, GrantRoleRequest,
        LoginRequest, MintTokenRequest, RejectChangeRequest, ResetConsumeRequest,
        SessionRevokeRequest, SetupConsumeRequest,
    };

    pub trait Sealed {}

    impl Sealed for ChangePasswordRequest {}
    impl Sealed for CreatePageRequest {}
    impl Sealed for CreateUserRequest {}
    impl Sealed for GrantRoleRequest {}
    impl Sealed for LoginRequest {}
    impl Sealed for MintTokenRequest {}
    impl Sealed for ProposeChangeRequest {}
    impl Sealed for RejectChangeRequest {}
    impl Sealed for ResetConsumeRequest {}
    impl Sealed for SessionRevokeRequest {}
    impl Sealed for SetupConsumeRequest {}
}

/// One decoded request, keyed by wire name. A value is `None` only for a nullable field that was absent or `null`.
#[derive(Debug)]
pub struct DecodedFields {
    values: Vec<(&'static str, Option<JsonText>)>,
}

impl DecodedFields {
    /// A `Required` or `DefaultEmpty` field, which always decodes to a value.
    pub fn text(&mut self, name: &str) -> JsonText {
        // `finish` gives every Required and DefaultEmpty field a value, so no request body reaches this panic; only a
        // `from_fields` that reads a nullable field here or reads a field twice does, and every DTO is decoded in tests.
        self.nullable(name)
            .unwrap_or_else(|| panic!("non-nullable request field {name} has no value"))
    }

    /// A `NullableDefaultNull` field.
    pub fn nullable(&mut self, name: &str) -> Option<JsonText> {
        // `finish` holds one entry per `FIELDS` row, so only a `from_fields` naming a field missing from its own table
        // reaches this panic, never a request body; every DTO is decoded in tests.
        let (_, value) = self
            .values
            .iter_mut()
            .find(|(field, _)| *field == name)
            .unwrap_or_else(|| panic!("{name} is not in the request field table"));
        value.take()
    }
}

/// Why a request body did not decode. Every route answers any of these with one fixed public code and message, so
/// the text need not match kotlinx's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestDecodeError {
    #[error("Invalid JSON at UTF-16 offset {0}")]
    Syntax(usize),
    #[error("Encountered an unknown key '{0}'")]
    UnknownKey(String),
    #[error("Field '{0}' is required but it was missing")]
    MissingField(&'static str),
    #[error("Expected a string value for key '{0}'")]
    NotAString(&'static str),
    #[error("Expected a JSON object")]
    NotAnObject,
}

/// `RestJson.decodeFromString(T.serializer(), text)` for a request DTO.
///
/// The text is the body after the route's strict UTF-8 decode, so a lone surrogate can only arrive as a `\u` escape.
// Callers answer a decode error with a 400 (invalid_auth_request, invalid_propose_request, invalid_create_request);
// it never becomes a 500.
pub fn decode_rest<T: RequestDto>(text: &str) -> Result<T, RequestDecodeError> {
    let raw: Vec<u16> = text.encode_utf16().collect();
    let mut reader = Reader { raw: &raw, at: 0 };
    let mut seen: Vec<Option<Option<JsonText>>> = vec![None; T::FIELDS.len()];
    expect(&mut reader, OPEN_BRACE)?;
    if reader.peek() == Some(COMMA) {
        return Err(RequestDecodeError::Syntax(reader.at));
    }
    // Lenient like kotlinx's streaming decoder: a comma between members is optional, so
    // `{"a":"x" "b":"y"}` decodes; a leading or trailing comma refuses. Strings keep raw control characters and
    // unpaired surrogate escapes, as the shared lexer does for the tree reader.
    loop {
        let comma = consume(&mut reader, COMMA);
        if matches!(
            reader.peek(),
            None | Some(CLOSE_BRACE | CLOSE_BRACKET | COLON | COMMA)
        ) {
            if comma {
                return Err(RequestDecodeError::Syntax(reader.at));
            }
            break;
        }
        let key = reader
            .key()
            .map_err(|_| RequestDecodeError::Syntax(reader.at))?;
        let index = T::FIELDS
            .iter()
            .position(|field| key == JsonText::from(field.name))
            .ok_or_else(|| RequestDecodeError::UnknownKey(jvm_utf8(&key)))?;
        let field = T::FIELDS[index];
        let value = if field.kind == FieldKind::NullableDefaultNull && consume_null(&mut reader) {
            None
        } else if reader.peek() == Some(QUOTE) {
            Some(
                reader
                    .string()
                    .map_err(|_| RequestDecodeError::Syntax(reader.at))?,
            )
        } else {
            return Err(RequestDecodeError::NotAString(field.name));
        };
        // A duplicate key is decoded and type-checked at every occurrence; the last one wins.
        seen[index] = Some(value);
    }
    expect(&mut reader, CLOSE_BRACE)?;
    if reader.peek().is_some() {
        return Err(RequestDecodeError::Syntax(reader.at));
    }
    finish::<T>(seen)
}

/// `RestJson.decodeFromJsonElement(T.serializer(), arguments)` for a request DTO, over the tree the MCP transport
/// parsed from a tool call's arguments.
///
/// The tree has already kept only the last of duplicate keys, so an invalid earlier occurrence is never seen, unlike
/// [`decode_rest`]. A value must be a quoted string (an unquoted literal such as `true` or `5` refuses), `null` is
/// accepted only for a nullable field, and an unknown key refuses.
// A decode error is an invalid_propose_request tool error.
pub fn decode_mcp<T: RequestDto>(arguments: &JsonTree) -> Result<T, RequestDecodeError> {
    let JsonTree::Object(members) = arguments else {
        return Err(RequestDecodeError::NotAnObject);
    };
    if let Some(key) = members.keys().find(|key| {
        !T::FIELDS
            .iter()
            .any(|field| **key == JsonText::from(field.name))
    }) {
        return Err(RequestDecodeError::UnknownKey(jvm_utf8(key)));
    }
    let seen = T::FIELDS
        .iter()
        .map(|field| {
            members
                .get(&JsonText::from(field.name))
                .map(|value| match value {
                    JsonTree::String(text) => Ok(Some(text.clone())),
                    JsonTree::Null if field.kind == FieldKind::NullableDefaultNull => Ok(None),
                    _ => Err(RequestDecodeError::NotAString(field.name)),
                })
                .transpose()
        })
        .collect::<Result<Vec<_>, _>>()?;
    finish::<T>(seen)
}

/// The text as Kotlin's `encodeToByteArray()` writes a `String` on the JVM: each unpaired surrogate becomes `?`.
pub fn jvm_utf8(text: &JsonText) -> String {
    char::decode_utf16(text.0.iter().copied())
        .map(|unit| unit.unwrap_or('?'))
        .collect()
}

fn finish<T: RequestDto>(seen: Vec<Option<Option<JsonText>>>) -> Result<T, RequestDecodeError> {
    let values = T::FIELDS
        .iter()
        .zip(seen)
        .map(|(field, value)| {
            let value = match (value, field.kind) {
                (Some(value), _) => value,
                (None, FieldKind::Required) => {
                    return Err(RequestDecodeError::MissingField(field.name));
                }
                (None, FieldKind::NullableDefaultNull) => None,
                (None, FieldKind::DefaultEmpty) => Some(JsonText(Vec::new())),
            };
            Ok((field.name, value))
        })
        .collect::<Result<_, _>>()?;
    Ok(T::from_fields(DecodedFields { values }))
}

fn expect(reader: &mut Reader<'_>, unit: u16) -> Result<(), RequestDecodeError> {
    if reader.peek() == Some(unit) {
        reader.at += 1;
        Ok(())
    } else {
        Err(RequestDecodeError::Syntax(reader.at))
    }
}

fn consume(reader: &mut Reader<'_>, unit: u16) -> bool {
    let found = reader.peek() == Some(unit);
    if found {
        reader.at += 1;
    }
    found
}

// kotlinx's tryConsumeNull: `null` counts only when the next unit cannot continue a literal, so `nullx` is not null
// (and then refuses, as a non-string).
fn consume_null(reader: &mut Reader<'_>) -> bool {
    reader.peek();
    let rest = &reader.raw[reader.at..];
    let found = rest.starts_with(&NULL) && rest.get(4).is_none_or(|unit| is_delimiter(*unit));
    if found {
        reader.at += 4;
    }
    found
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::ProposeChangeRequest;
    use crate::rest::{
        ChangePasswordRequest, CreateUserRequest, GrantRoleRequest, LoginRequest, MintTokenRequest,
        RejectChangeRequest, ResetConsumeRequest, SessionRevokeRequest, SetupConsumeRequest,
    };
    use serde::{Deserialize, Serialize};

    /// The JVM `RestJson.encodeToString` bytes for a case of `tests/fixtures/response-encoding/responses.tsv`.
    pub(crate) fn jvm_response(case: &str) -> &'static str {
        response_corpus()
            .find(|(name, _)| *name == case)
            .unwrap_or_else(|| panic!("no JVM response case {case}"))
            .1
    }

    pub(crate) fn response_corpus() -> impl Iterator<Item = (&'static str, &'static str)> {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/response-encoding/responses.tsv"
        ))
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split_once('\t').expect("case and encoding"))
    }

    /// One entry of the shared server/frontend transcription fixture.
    pub(crate) fn wire_golden(key: &str) -> serde_json::Value {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../frontend/src/api/__fixtures__/wire-golden.json"
        )))
        .unwrap();
        fixture[key].clone()
    }

    /// A frozen REST golden with `{{key}}` placeholders replaced inside string values, as Kotlin's `RestGolden.load`.
    pub(crate) fn rest_golden(file: &str, substitutions: &[(&str, &str)]) -> serde_json::Value {
        fn substitute(value: &mut serde_json::Value, substitutions: &[(&str, &str)]) {
            match value {
                serde_json::Value::String(text) => {
                    for (key, replacement) in substitutions {
                        *text = text.replace(&format!("{{{{{key}}}}}"), replacement);
                    }
                }
                serde_json::Value::Array(values) => {
                    values.iter_mut().for_each(|v| substitute(v, substitutions))
                }
                serde_json::Value::Object(values) => values
                    .values_mut()
                    .for_each(|v| substitute(v, substitutions)),
                _ => {}
            }
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../server/src/test/resources/golden/rest")
            .join(file);
        let mut golden = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        substitute(&mut golden, substitutions);
        golden
    }

    /// The parsed tree of a DTO's RestJson encoding (the Kotlin goldens compare parsed trees, not bytes).
    pub(crate) fn encoded_tree(value: &impl Serialize) -> serde_json::Value {
        serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Defaults {
        #[serde(default)]
        nullable: Option<String>,
        #[serde(default)]
        enabled: bool,
    }

    #[test]
    fn explicit_nulls_and_encoded_defaults_match_rest_json() {
        #[derive(Serialize, Deserialize)]
        struct NullableDefault {
            #[serde(default)]
            comment: Option<String>,
        }
        // JVM RestJson decodes an omitted nullable default and re-encodes it as a present null.
        let nullable_default: NullableDefault = serde_json::from_str("{}").unwrap();
        assert_eq!(
            serde_json::to_string(&nullable_default).unwrap(),
            r#"{"comment":null}"#
        );
        let value: Defaults = serde_json::from_str("{}").unwrap();
        assert_eq!(
            value,
            Defaults {
                nullable: None,
                enabled: false
            }
        );
        assert_eq!(
            serde_json::to_string(&value).unwrap(),
            r#"{"nullable":null,"enabled":false}"#
        );
        assert_eq!(
            serde_json::from_str::<Defaults>(r#"{"nullable":null,"enabled":false}"#).unwrap(),
            value
        );
        assert!(serde_json::from_str::<Defaults>(r#"{"unknown":false}"#).is_err());
    }

    /// `CreatePageRequest` (a write DTO ported elsewhere) is the one request class with all three field kinds, so the
    /// corpora use its table as the synthetic one-field-per-kind class.
    struct CreatePageTable {
        root: JsonText,
        folder: JsonText,
        title: JsonText,
        slug: Option<JsonText>,
        body: Option<JsonText>,
        kind: Option<JsonText>,
    }

    impl sealed::Sealed for CreatePageTable {}

    impl RequestDto for CreatePageTable {
        const FIELDS: &'static [RequestField] = &[
            RequestField::required("root"),
            RequestField::default_empty("folder"),
            RequestField::required("title"),
            RequestField::nullable("slug"),
            RequestField::nullable("body"),
            RequestField::nullable("type"),
        ];

        fn from_fields(mut fields: DecodedFields) -> Self {
            Self {
                root: fields.text("root"),
                folder: fields.text("folder"),
                title: fields.text("title"),
                slug: fields.nullable("slug"),
                body: fields.nullable("body"),
                kind: fields.nullable("type"),
            }
        }
    }

    /// Each DTO's fields read back from the struct, so the corpus also checks every `from_fields` wire mapping.
    trait Fields {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)>;
    }

    impl Fields for CreatePageTable {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("root", Some(&self.root)),
                ("folder", Some(&self.folder)),
                ("title", Some(&self.title)),
                ("slug", self.slug.as_ref()),
                ("body", self.body.as_ref()),
                ("type", self.kind.as_ref()),
            ]
        }
    }

    impl Fields for ProposeChangeRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("operation", Some(&self.operation)),
                ("root", self.root.as_ref()),
                ("page_id", self.page_id.as_ref()),
                ("base_hash", self.base_hash.as_ref()),
                ("target_path", self.target_path.as_ref()),
                ("proposed_content", Some(&self.proposed_content)),
                ("rationale", Some(&self.rationale)),
            ]
        }
    }

    impl Fields for LoginRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("username", Some(&self.username)),
                ("password", Some(&self.password)),
            ]
        }
    }

    impl Fields for SetupConsumeRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("token", Some(&self.token)),
                ("username", Some(&self.username)),
                ("password", Some(&self.password)),
            ]
        }
    }

    impl Fields for ResetConsumeRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("token", Some(&self.token)),
                ("new_password", Some(&self.new_password)),
            ]
        }
    }

    impl Fields for ChangePasswordRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("current_password", Some(&self.current_password)),
                ("new_password", Some(&self.new_password)),
            ]
        }
    }

    impl Fields for CreateUserRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("username", Some(&self.username)),
                ("display_name", self.display_name.as_ref()),
                ("role", Some(&self.role)),
            ]
        }
    }

    impl Fields for SessionRevokeRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![("user_id", Some(&self.user_id))]
        }
    }

    impl Fields for MintTokenRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![("label", Some(&self.label)), ("mode", Some(&self.mode))]
        }
    }

    impl Fields for GrantRoleRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![
                ("issuer", Some(&self.issuer)),
                ("external_id", Some(&self.external_id)),
                ("role", Some(&self.role)),
            ]
        }
    }

    impl Fields for RejectChangeRequest {
        fn fields(&self) -> Vec<(&'static str, Option<&JsonText>)> {
            vec![("comment", self.comment.as_ref())]
        }
    }

    fn hex(text: &JsonText) -> String {
        text.0.iter().fold(String::new(), |mut out, unit| {
            let _ = write!(out, "{unit:04x}");
            out
        })
    }

    /// The corpora's rendering of a decoded request: each field as hex UTF-16 units, or `null`.
    fn outcome<T: Fields>(decoded: Result<T, RequestDecodeError>) -> String {
        decoded.map_or("refused".to_owned(), |dto| {
            dto.fields()
                .iter()
                .fold("ok".to_owned(), |mut out, (name, value)| {
                    let _ = write!(out, " {name}={}", value.map_or("null".to_owned(), hex));
                    out
                })
        })
    }

    fn rest_outcome(dto: &str, text: &str) -> String {
        match dto {
            "ProposeChangeRequest" => outcome(decode_rest::<ProposeChangeRequest>(text)),
            "CreatePageRequest" => outcome(decode_rest::<CreatePageTable>(text)),
            "LoginRequest" => outcome(decode_rest::<LoginRequest>(text)),
            "SetupConsumeRequest" => outcome(decode_rest::<SetupConsumeRequest>(text)),
            "ResetConsumeRequest" => outcome(decode_rest::<ResetConsumeRequest>(text)),
            "ChangePasswordRequest" => outcome(decode_rest::<ChangePasswordRequest>(text)),
            "CreateUserRequest" => outcome(decode_rest::<CreateUserRequest>(text)),
            "SessionRevokeRequest" => outcome(decode_rest::<SessionRevokeRequest>(text)),
            "MintTokenRequest" => outcome(decode_rest::<MintTokenRequest>(text)),
            "GrantRoleRequest" => outcome(decode_rest::<GrantRoleRequest>(text)),
            "RejectChangeRequest" => outcome(decode_rest::<RejectChangeRequest>(text)),
            _ => panic!("unknown corpus DTO {dto}"),
        }
    }

    fn mcp_outcome(dto: &str, text: &str) -> String {
        let Ok(tree) = JsonTree::parse(text) else {
            return "unparsed".to_owned();
        };
        match dto {
            "ProposeChangeRequest" => outcome(decode_mcp::<ProposeChangeRequest>(&tree)),
            "CreatePageRequest" => outcome(decode_mcp::<CreatePageTable>(&tree)),
            _ => panic!("unknown corpus DTO {dto}"),
        }
    }

    pub(crate) fn unhex(hex: &str) -> String {
        let units: Vec<u16> = (0..hex.len())
            .step_by(4)
            .map(|at| u16::from_str_radix(&hex[at..at + 4], 16).unwrap())
            .collect();
        String::from_utf16(&units).expect("request bodies arrive as valid Unicode")
    }

    fn check_corpus(corpus: &str, decode: fn(&str, &str) -> String) -> usize {
        let mut count = 0;
        for row in corpus.lines().filter(|line| !line.starts_with('#')) {
            let [dto, input, expected] = row.split('\t').collect::<Vec<_>>()[..] else {
                panic!("malformed corpus row {row:?}");
            };
            let text = unhex(input);
            assert_eq!(decode(dto, &text), expected, "{dto} {text:?}");
            count += 1;
        }
        count
    }

    // Not in the Kotlin suite: kotlinx's streaming acceptance (comma forms, whitespace classes, null boundaries, raw
    // controls, escapes, duplicates type-checked per occurrence, top-level shapes, trailing text) for every REST request
    // DTO, against the JVM.
    #[test]
    fn the_jvm_rest_corpus_matches_decode_from_string_for_every_request_dto() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/request-decoding/rest.tsv"
        ));
        assert_eq!(check_corpus(corpus, rest_outcome), 725);
    }

    // Not in the Kotlin suite: the MCP propose_change entry decodes a parsed tree, so collapsed duplicates and the
    // tree reader's own refusals differ from REST, against the JVM.
    #[test]
    fn the_jvm_mcp_corpus_matches_decode_from_json_element() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/request-decoding/mcp.tsv"
        ));
        assert_eq!(check_corpus(corpus, mcp_outcome), 659);
    }

    const ESC: &str = "q\"b\\s/\u{8}\u{c}\n\r\t\0\u{1f} é 編 😀 \u{7f}\u{2028}";
    const HASH: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ID1: &str = "01900000-0000-7000-9000-000000000001";
    const ID2: &str = "01900000-0000-7000-9000-000000000002";
    const PAGE: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const TIME: &str = "2026-06-01T12:00:00Z";

    fn s(value: &str) -> String {
        value.to_owned()
    }

    fn some(value: &str) -> Option<String> {
        Some(value.to_owned())
    }

    /// The Rust encoding of one general response case, built from the same values as the oracle.
    fn response_case(case: &str) -> String {
        use crate::rest::*;
        use crate::*;
        use serde_json::{Map, Value, json};

        fn encode(value: &impl Serialize) -> String {
            serde_json::to_string(value).unwrap()
        }
        let ada = DiscussionActorDto {
            key: s("human:ada"),
            kind: s("human"),
            label: s("Ada"),
        };
        let range = |byte_start, byte_end| DiscussionRangeDto {
            byte_start,
            byte_end,
        };
        let comment = |id: &str,
                       author: &DiscussionActorDto,
                       edited_at,
                       retracted,
                       html: &str,
                       markdown: &str| {
            DiscussionCommentDto {
                id: s(id),
                author: author.clone(),
                created: s(TIME),
                edited_at,
                retracted,
                html: s(html),
                markdown: s(markdown),
            }
        };
        let summary = |id: &str,
                       operation: &str,
                       status: &str,
                       root: &str,
                       target: &str,
                       page_id,
                       drifted,
                       label: &str,
                       rationale: &str| {
            ChangeSummary {
                id: s(id),
                operation: s(operation),
                status: s(status),
                root: s(root),
                target_path: s(target),
                page_id,
                base_drifted: drifted,
                author_label: s(label),
                created_at: s(TIME),
                rationale: s(rationale),
            }
        };
        let broken = |target: &str, text: &str, reason: &str| BrokenLinkDto {
            page: s("guides/a.md"),
            target: s(target),
            text: s(text),
            reason: s(reason),
        };
        let heading = |id: &str, level, text: &str| HeadingDto {
            id: s(id),
            level,
            text: s(text),
        };
        let user = |id: &str, username: &str, display_name, disabled| UserResponse {
            id: s(id),
            username: s(username),
            display_name,
            disabled,
        };
        match case {
            "discussionList.full" => encode(&DiscussionListDto {
                discussions: vec![
                    DiscussionItemDto {
                        id: s(ID1),
                        page: DiscussionPageDto {
                            id: some(PAGE),
                            path: some("guides/a.md"),
                            resolution: s("id"),
                        },
                        status: some("open"),
                        state: s("exact"),
                        reason: None,
                        range: Some(range(3, 9)),
                        candidates: Some(DiscussionCandidatesDto {
                            count: 2,
                            items: vec![range(1, 2), range(-5, i32::MAX)],
                            truncated: false,
                        }),
                        placement: Some(DiscussionPlacementDto {
                            kind: s("block"),
                            id: some("b1"),
                            line: Some(9_007_199_254_740_993),
                        }),
                        quote: some(ESC),
                        comment_count: 4,
                        starter: Some(ada.clone()),
                        created: some(TIME),
                        updated: some("2026-06-01T12:00:00.123Z"),
                        range_content_hash: some(HASH),
                    },
                    DiscussionItemDto {
                        id: s(ID2),
                        page: DiscussionPageDto {
                            id: None,
                            path: None,
                            resolution: s("orphan"),
                        },
                        status: None,
                        state: s("orphaned"),
                        reason: some("anchor_missing"),
                        range: None,
                        candidates: None,
                        placement: Some(DiscussionPlacementDto {
                            kind: s("page"),
                            id: None,
                            line: None,
                        }),
                        quote: None,
                        comment_count: 0,
                        starter: None,
                        created: None,
                        updated: None,
                        range_content_hash: None,
                    },
                ],
                next: some("cursor-1"),
                discussions_available: true,
                reason: None,
            }),
            "discussionList.empty" => encode(&DiscussionListDto {
                discussions: Vec::new(),
                next: None,
                discussions_available: false,
                reason: some("discussions_disabled"),
            }),
            "discussionDetail.full" => {
                let Value::Object(discussion) = json!({
                    "id": ID1,
                    "comment_count": 2,
                    "anchor": {"kind": "quote", "line": -7, "tags": ["a", null, true, false]},
                    "status": null,
                    "long": 9_007_199_254_740_993_i64,
                    "text": ESC,
                }) else {
                    unreachable!()
                };
                let bot = DiscussionActorDto {
                    key: s("agent:x"),
                    kind: s("agent"),
                    label: s("bot"),
                };
                encode(&DiscussionDetailDto {
                    discussion: Some(discussion),
                    comments: vec![
                        comment(ID1, &bot, None, false, "<p>x &amp; y</p>", ESC),
                        comment(ID2, &ada, some("2026-06-02T00:00:00Z"), true, "", ""),
                    ],
                    next: some("c-2"),
                    discussions_available: true,
                    reason: None,
                })
            }
            "discussionDetail.absent" => encode(&DiscussionDetailDto {
                discussion: None,
                comments: Vec::new(),
                next: None,
                discussions_available: false,
                reason: some("unavailable"),
            }),
            "discussionPreview" => encode(&DiscussionPreviewDto {
                content_hash: s(HASH),
                byte_start: 0,
                byte_end: 9_999_999_999,
                selection: s("sel"),
                quote_text: s(ESC),
            }),
            "discussionMutation.comment" => encode(&DiscussionMutationDto {
                id: s(ID1),
                comment_id: some(ID2),
                commit: None,
            }),
            "discussionMutation.commit" => encode(&DiscussionMutationDto {
                id: s(ID1),
                comment_id: None,
                commit: some("abc123"),
            }),
            "proposeChangeResponse" => encode(&ProposeChangeResponse {
                id: s(ID1),
                status: s("PENDING"),
                unified_diff: s("@@ -1 +1 @@\n-a\n+b\n"),
            }),
            "listChanges" => encode(&ListChangesResponse {
                proposals: vec![
                    summary(
                        ID1,
                        "edit",
                        "PENDING",
                        "docs",
                        "guides/a.md",
                        some(PAGE),
                        false,
                        "ci-bot",
                        ESC,
                    ),
                    summary(
                        ID2, "create", "APPLIED", "archive", "new.md", None, true, "", "",
                    ),
                ],
            }),
            "changeDetail.pending" => encode(&ChangeDetail {
                id: s(ID1),
                operation: s("edit"),
                status: s("PENDING"),
                root: s("docs"),
                target_path: s("guides/a.md"),
                page_id: some(PAGE),
                base_hash: some(HASH),
                base_drifted: false,
                author_label: s("ci-bot"),
                author_issuer: s("agent"),
                author_external_id: s("pb_token"),
                created_at: s(TIME),
                rationale: s("r"),
                unified_diff: s("diff"),
                approver_issuer: None,
                approver_external_id: None,
                decision_comment: None,
                decided_at: None,
                applied_commit: None,
                status_reason: None,
            }),
            "changeDetail.decided" => encode(&ChangeDetail {
                id: s(ID2),
                operation: s("create"),
                status: s("FAILED"),
                root: s("archive"),
                target_path: s("new.md"),
                page_id: None,
                base_hash: None,
                base_drifted: true,
                author_label: s("label"),
                author_issuer: s("builtin"),
                author_external_id: s("alice"),
                created_at: s(TIME),
                rationale: s(ESC),
                unified_diff: s(""),
                approver_issuer: some("builtin"),
                approver_external_id: some("bob"),
                decision_comment: some("no"),
                decided_at: some("2026-06-02T00:00:00.000001Z"),
                applied_commit: some("deadbeef"),
                status_reason: some("create_path_taken"),
            }),
            "validateLinks.broken" => encode(&ValidateLinksResponse {
                broken: vec![
                    broken("./gone.md", "gone", "broken_missing"),
                    broken("#nope", ESC, "broken_anchor"),
                ],
            }),
            "validateLinks.clean" => encode(&ValidateLinksResponse { broken: Vec::new() }),
            "pageMetadata.full" => encode(&PageMetadataResponse {
                id: s(PAGE),
                root: s("docs"),
                path: s("guides/a.md"),
                url: some("/docs/guides/a"),
                permalink: format!("/p/docs/{PAGE}"),
                content_hash: s(HASH),
                commit: some("abc123"),
                title: s("A"),
                headings: vec![heading("intro", 1, "Intro"), heading("deep", 6, ESC)],
            }),
            "pageMetadata.sparse" => encode(&PageMetadataResponse {
                id: s(PAGE),
                root: s("docs"),
                path: s("shadowed.md"),
                url: None,
                permalink: format!("/p/docs/{PAGE}"),
                content_hash: s(HASH),
                commit: None,
                title: s(""),
                headings: Vec::new(),
            }),
            "pageResponse.full" => {
                let Value::Object(frontmatter) =
                    json!({"title": "A", "tags": ["ops", "deploy"], "empty": [], "esc": ESC})
                else {
                    unreachable!()
                };
                encode(&PageResponse {
                    id: s(PAGE),
                    root: s("docs"),
                    path: s("guides/a.md"),
                    slug: s("a"),
                    url: some("/docs/guides/a"),
                    title: s("A"),
                    markdown: s("# A\n"),
                    frontmatter,
                    content_hash: s(HASH),
                    id_materialized: true,
                    commit: some("abc123"),
                    citation: CitationDto {
                        page_id: s(PAGE),
                        heading_id: some("intro"),
                        path: s("guides/a.md"),
                        content_hash: s(HASH),
                        commit: some("abc123"),
                        uri: format!("plainbase://docs/{PAGE}#intro@{HASH}"),
                    },
                })
            }
            "pageResponse.sparse" => encode(&PageResponse {
                id: s(PAGE),
                root: s("docs"),
                path: s("shadowed.md"),
                slug: s("shadowed"),
                url: None,
                title: s("Shadowed"),
                markdown: s(""),
                frontmatter: Map::new(),
                content_hash: s(HASH),
                id_materialized: false,
                commit: None,
                citation: CitationDto {
                    page_id: s(PAGE),
                    heading_id: None,
                    path: s("shadowed.md"),
                    content_hash: s(HASH),
                    commit: None,
                    uri: format!("plainbase://docs/{PAGE}@{HASH}"),
                },
            }),
            "loginResponse" => encode(&LoginResponse {
                csrf_token: s("abc"),
            }),
            "sessionResponse.anonymous" => encode(&SessionResponse {
                authenticated: false,
                username: None,
                csrf_token: None,
                auth_mode: s("builtin"),
            }),
            "sessionResponse.authenticated" => encode(&SessionResponse {
                authenticated: true,
                username: some("alice"),
                csrf_token: some("abc"),
                auth_mode: s("builtin"),
            }),
            "createdUserResponse" => encode(&CreatedUserResponse {
                id: s("u1"),
                username: s("bob"),
                reset_token: s("tok"),
            }),
            "userListResponse.one" => encode(&UserListResponse {
                users: vec![user("u1", "bob", None, false)],
            }),
            "userListResponse.two" => encode(&UserListResponse {
                users: vec![
                    user("u1", "bob", None, false),
                    user("u2", ESC, some("Bob B"), true),
                ],
            }),
            "tokenListResponse" => encode(&TokenListResponse {
                tokens: vec![
                    TokenMetaResponse {
                        id: s("t1"),
                        label: s("ci"),
                        mode: s("propose"),
                        created_at: s(TIME),
                        last_used_at: None,
                        expires_at: None,
                        revoked_at: None,
                    },
                    TokenMetaResponse {
                        id: s("t2"),
                        label: s("x"),
                        mode: s("commit"),
                        created_at: s(TIME),
                        last_used_at: some(TIME),
                        expires_at: some(TIME),
                        revoked_at: some(TIME),
                    },
                ],
            }),
            "createdTokenResponse" => encode(&CreatedTokenResponse {
                id: s("t1"),
                plaintext: s("pb_secret"),
            }),
            "auditListResponse" => encode(&AuditListResponse {
                entries: vec![
                    AuditEntryResponse {
                        id: s("a1"),
                        ts: s(TIME),
                        principal_kind: s("human"),
                        issuer: None,
                        external_id: None,
                        action: s("page.write"),
                        resource: s("guides/a.md"),
                        decision: s("allow"),
                    },
                    AuditEntryResponse {
                        id: s("a2"),
                        ts: s(TIME),
                        principal_kind: s("agent"),
                        issuer: some("builtin"),
                        external_id: some("x"),
                        action: s("proposal"),
                        resource: s("proposal:p"),
                        decision: s("deny"),
                    },
                ],
            }),
            "roleListResponse" => encode(&RoleListResponse {
                roles: vec![RoleResponse {
                    issuer: s("proxy"),
                    external_id: s("ada@example.com"),
                    role: s("admin"),
                    created_at: s(TIME),
                }],
            }),
            "historyResponse.full" => encode(&HistoryResponse {
                git_enabled: true,
                commits: vec![CommitDto {
                    sha: s("1111"),
                    author_name: s("Ada"),
                    author_email: s("ada@example.com"),
                    author_time: s(TIME),
                    committer_name: s("Bob"),
                    committer_email: s("bob@example.com"),
                    committer_time: s("2026-06-01T12:00:00.500Z"),
                    message: s(ESC),
                }],
            }),
            "historyResponse.off" => encode(&HistoryResponse {
                git_enabled: false,
                commits: Vec::new(),
            }),
            "diffResponse" => encode(&DiffResponse {
                git_enabled: true,
                from: s("1111"),
                to: s("2222"),
                path: s("guides/a.md"),
                unified_diff: s("--- a\n+++ b\n"),
            }),
            "applyResult.defaults" => encode(&ApplyResultResponse {
                new_hash: s(HASH),
                commit_sha: None,
                applied_at: s(TIME),
                warnings: None,
            }),
            "applyResult.full" => encode(&ApplyResultResponse {
                new_hash: s(HASH),
                commit_sha: some("abc"),
                applied_at: s(TIME),
                warnings: Some(vec![s("reindex_deferred")]),
            }),
            "applyResult.emptyWarnings" => encode(&ApplyResultResponse {
                new_hash: s(HASH),
                commit_sha: None,
                applied_at: s(TIME),
                warnings: Some(Vec::new()),
            }),
            "conflicted.defaultCode" => encode(&ConflictedResponse::new(some(HASH), some("a.md"))),
            "conflicted.allDefaults" => encode(&ConflictedResponse::new(None, None)),
            "rebased.defaultStatus" => encode(&RebasedResponse::new(s(HASH), s("diff\n"))),
            _ => panic!("no Rust value for response case {case}"),
        }
    }

    // Not in the Kotlin suite: the exact RestJson bytes of every response DTO (key order, present nulls, encoded
    // defaults taken from Kotlin's own default constructors, Int and Long edges, escaping, nested objects), against the
    // JVM. The `native.`, `request.` and `map.` rows are checked by the tests that port or extend them in each DTO file.
    #[test]
    fn the_jvm_response_corpus_matches_rest_json_bytes() {
        let mut general = 0;
        let mut prefixed = [("native.", 0), ("request.", 0), ("map.", 0)];
        for (case, expected) in response_corpus() {
            if let Some((_, count)) = prefixed
                .iter_mut()
                .find(|(prefix, _)| case.starts_with(prefix))
            {
                *count += 1;
                continue;
            }
            assert_eq!(response_case(case), expected, "{case}");
            general += 1;
        }
        assert_eq!(general, 36);
        assert_eq!(prefixed, [("native.", 8), ("request.", 5), ("map.", 15)]);
    }

    #[test]
    fn a_lone_surrogate_survives_decoding_and_leaves_as_a_question_mark() {
        let request =
            decode_rest::<RejectChangeRequest>(r#"{"comment":"a\uD800b\uDC00"}"#).unwrap();
        let comment = request.comment.unwrap();
        assert_eq!(comment.0, [0x61, 0xd800, 0x62, 0xdc00]);
        assert_eq!(jvm_utf8(&comment), "a?b?");
        assert_eq!(jvm_utf8(&JsonText::from("é😀")), "é😀");
    }

    #[test]
    fn the_shared_json_reader_preserves_a_lone_surrogate_for_quote_validation() {
        let anchors = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion-request-parser/lone-surrogate-quotes.jsonl"
        ));
        assert_eq!(anchors.lines().count(), 2);
        for anchor in anchors.lines() {
            let JsonTree::Object(ref fields) = JsonTree::parse(anchor).unwrap() else {
                panic!("expected a quote anchor object: {anchor}");
            };
            assert_eq!(
                fields.get(&JsonText::from("selected_text")),
                Some(&JsonTree::String(JsonText(vec![0xd800])))
            );
        }
    }

    #[test]
    fn a_duplicate_key_is_type_checked_at_every_occurrence_over_rest_but_not_over_a_tree() {
        let text = r#"{"comment":5,"comment":"x"}"#;
        assert_eq!(
            decode_rest::<RejectChangeRequest>(text),
            Err(RequestDecodeError::NotAString("comment"))
        );
        let tree = JsonTree::parse(text).unwrap();
        assert_eq!(
            decode_mcp::<RejectChangeRequest>(&tree).unwrap().comment,
            Some(JsonText::from("x"))
        );
    }
}
