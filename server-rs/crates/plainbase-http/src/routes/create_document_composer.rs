//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/CreateDocumentComposer.kt`.

use std::fmt::Write;

use super::invalid_typed_create_field;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ComposeDocumentError {
    #[error("Invalid typed document input")]
    InvalidTypedDocumentInput,
}

/// The shared server-composed frontmatter/body seam for direct creation and agent create-degrade.
/// Explicit agent proposals instead patch their whole document; create-apply writes stored bytes verbatim,
/// so neither path composes again. Legacy bytes are frozen; a non-null type opts into an extra type line.
/// Typed fields validate before quote-always emission. Null type retains legacy Unicode limitations.
// The HTTP layer answers composition failures with 500 internal_error. Keep the error typed
// here so the HTTP boundary, rather than this composer, decides containment.
pub fn compose_document(
    id: &[u16],
    title: &[u16],
    slug: Option<&[u16]>,
    body: Option<&[u16]>,
    r#type: Option<&[u16]>,
) -> Result<Vec<u8>, ComposeDocumentError> {
    if r#type.is_some_and(|kind| invalid_typed_create_field(title, slug, kind, body).is_some()) {
        return Err(ComposeDocumentError::InvalidTypedDocumentInput);
    }
    let mut document = String::from("---\nid: ");
    append_utf8(&mut document, id);
    document.push('\n');
    if let Some(kind) = r#type {
        document.push_str("type: ");
        yaml_double_quoted(&mut document, kind);
        document.push('\n');
    }
    document.push_str("title: ");
    yaml_double_quoted(&mut document, title);
    document.push('\n');
    if let Some(slug) = slug {
        document.push_str("slug: ");
        yaml_double_quoted(&mut document, slug);
        document.push('\n');
    }
    document.push_str("---\n\n");
    if let Some(body) = body {
        append_utf8(&mut document, body);
    }
    Ok(document.into_bytes())
}

fn append_utf8(out: &mut String, value: &[u16]) {
    // Match the JVM UTF-8 encoder: replace each malformed UTF-16 unit with ASCII '?', not U+FFFD.
    out.extend(char::decode_utf16(value.iter().copied()).map(|decoded| decoded.unwrap_or('?')));
}

/// C-style escapes round-trip through the reader, rather than YAML flow-folding embedded newlines.
/// Escaping every other C0 control keeps one valid flow line even if upstream validation is bypassed.
fn yaml_double_quoted(out: &mut String, value: &[u16]) {
    out.push('"');
    // The JVM server scans UTF-16 units and transforms only ASCII controls and quotes. Decoding intact
    // surrogate pairs together preserves astral UTF-8 while legacy unpaired units become '?'.
    for decoded in char::decode_utf16(value.iter().copied()) {
        match decoded.unwrap_or('?') {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // String's formatter is infallible, and primitive hex formatting cannot return an error.
            c if c < ' ' => write!(out, "\\u{:04x}", u32::from(c)).expect("writing to a String"),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Case {
        name: &'static str,
        id: Vec<u16>,
        title: Vec<u16>,
        slug: Option<Vec<u16>>,
        body: Option<Vec<u16>>,
        kind: Option<Vec<u16>>,
        invalid: Option<&'static str>,
        bytes: Option<Vec<u8>>,
    }

    fn decode_units(hex: &str) -> Option<Vec<u16>> {
        if hex == "-" {
            return None;
        }
        assert_eq!(hex.len() % 4, 0);
        Some(
            (0..hex.len())
                .step_by(4)
                .map(|i| u16::from_str_radix(&hex[i..i + 4], 16).unwrap())
                .collect(),
        )
    }

    fn corpus() -> Vec<Case> {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/create-document/corpus.tsv"
        ));
        let cases: Vec<_> = corpus
            .lines()
            .map(|line| {
                let cells: Vec<_> = line.split('\t').collect();
                assert_eq!(cells.len(), 8);
                Case {
                    name: cells[0],
                    id: decode_units(cells[1]).unwrap(),
                    title: decode_units(cells[2]).unwrap(),
                    slug: decode_units(cells[3]),
                    body: decode_units(cells[4]),
                    kind: decode_units(cells[5]),
                    invalid: (cells[6] != "-").then_some(cells[6]),
                    bytes: (cells[7] != "!").then(|| {
                        assert_eq!(cells[7].len() % 2, 0);
                        (0..cells[7].len())
                            .step_by(2)
                            .map(|i| u8::from_str_radix(&cells[7][i..i + 2], 16).unwrap())
                            .collect()
                    }),
                }
            })
            .collect();
        assert_eq!(cases.len(), 45);
        cases
    }

    fn assert_case(case: &Case) {
        if let Some(kind) = case.kind.as_deref() {
            assert_eq!(
                invalid_typed_create_field(
                    &case.title,
                    case.slug.as_deref(),
                    kind,
                    case.body.as_deref()
                ),
                case.invalid,
                "{} invalid field",
                case.name
            );
        }
        let actual = compose_document(
            &case.id,
            &case.title,
            case.slug.as_deref(),
            case.body.as_deref(),
            case.kind.as_deref(),
        );
        match &case.bytes {
            Some(expected) => assert_eq!(actual.as_ref().unwrap(), expected, "{} bytes", case.name),
            None => assert_eq!(
                actual.unwrap_err().to_string(),
                "Invalid typed document input",
                "{} error",
                case.name
            ),
        }
    }

    #[test]
    fn composer_and_validator_match_the_jvm_oracle() {
        for case in corpus() {
            assert_case(&case);
        }
    }

    #[test]
    fn typed_metadata_rejects_forbidden_unicode_while_paired_surrogates_survive_utf_8_composition()
    {
        let cases: Vec<_> = corpus()
            .into_iter()
            .filter(|case| case.name.starts_with("native-"))
            .collect();
        assert_eq!(cases.len(), 32);
        for case in cases {
            assert_case(&case);
        }
    }

    #[test]
    fn legacy_null_type_composition_keeps_its_exact_bytes_natively() {
        let case = corpus()
            .into_iter()
            .find(|case| case.name == "legacy-native")
            .unwrap();
        assert!(case.kind.is_none());
        // Rust has explicit arguments, so both Kotlin's omitted and explicit null type are None.
        assert_case(&case);
    }
}
