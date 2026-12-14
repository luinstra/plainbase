use std::borrow::Cow;
use std::collections::BTreeMap;

use axum::{body::to_bytes, response::Response};
use http::header;
use plainbase_domain::compat;
use plainbase_http::routes::take_media_range;
use serde_json::{Value, value::RawValue};

pub type RawObject = BTreeMap<String, Box<RawValue>>;

pub fn primitive_content(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(text) => Cow::Borrowed(text),
        Value::Bool(true) => Cow::Borrowed("true"),
        Value::Bool(false) => Cow::Borrowed("false"),
        Value::Null => Cow::Borrowed("null"),
        Value::Number(number) => Cow::Owned(number.to_string()),
        _ => panic!("expected a JSON primitive, got {value}"),
    }
}

pub fn raw_primitive_content(value: &RawValue) -> Cow<'_, str> {
    let raw = value.get();
    match raw.as_bytes().first() {
        Some(b'"') => Cow::Owned(serde_json::from_str(raw).expect("JSON string")),
        Some(b'{' | b'[') => panic!("expected a JSON primitive, got {raw}"),
        _ => Cow::Borrowed(raw),
    }
}

pub fn primitive_long(value: &RawValue) -> Option<i64> {
    // Keep the token's spelling so 2e1 can decode as 20 while 20.0 still fails.
    let content = raw_primitive_content(value);
    let text = content.trim_matches([' ', '\t', '\r', '\n']);
    let text = text
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .unwrap_or(text);
    if text.starts_with('+') {
        return None;
    }
    let Some((mantissa, exponent)) = text.split_once(['e', 'E']) else {
        return text.parse().ok();
    };
    let mantissa: i64 = mantissa.parse().ok()?;
    let exponent: i64 = if matches!(exponent, "" | "+" | "-") {
        0
    } else {
        exponent.parse().ok()?
    };
    let integer = mantissa as f64 * 10_f64.powf(exponent as f64);
    (integer.fract() == 0.0 && integer.abs() <= i64::MAX as f64).then_some(integer as i64)
}

pub fn primitive_int(value: &RawValue) -> Option<i32> {
    i32::try_from(primitive_long(value)?).ok()
}

fn media_type(mut field: &str) -> (&str, Vec<(String, String)>) {
    let mut parameters = Vec::new();
    let media = take_media_range(&mut field, |name, value| {
        if !name.is_empty() {
            parameters.push((name.to_ascii_lowercase(), value.to_ascii_lowercase()));
        }
    });
    assert!(field.is_empty(), "expected a single content type");
    (media, parameters)
}

pub fn assert_utf8_media_type(response: &Response, expected_type: &str, expected_subtype: &str) {
    let header = response.headers()[header::CONTENT_TYPE]
        .to_str()
        .expect("text content type");
    let (media, parameters) = media_type(header);
    let (kind, subtype) = media.split_once('/').expect("media type and subtype");
    assert!(
        compat::trim(kind).eq_ignore_ascii_case(expected_type),
        "{header}"
    );
    assert!(
        compat::trim(subtype).eq_ignore_ascii_case(expected_subtype),
        "{header}"
    );
    assert_eq!(parameters, [("charset".into(), "utf-8".into())]);
}

pub async fn body_as_text(
    response: Response,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let (_, parameters) = media_type(response.headers()[header::CONTENT_TYPE].to_str()?);
    let charset = parameters
        .iter()
        .find(|(name, _)| name == "charset")
        .map_or("utf-8", |(_, value)| value);
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    let text = match charset {
        "utf-8" | "utf8" => compat::decode_to_string(&bytes),
        "iso-8859-1" | "iso8859-1" | "latin1" => bytes.iter().copied().map(char::from).collect(),
        "us-ascii" | "ascii" => bytes
            .iter()
            .map(|&byte| {
                if byte.is_ascii() {
                    char::from(byte)
                } else {
                    char::REPLACEMENT_CHARACTER
                }
            })
            .collect(),
        "utf-16" | "utf-16be" | "utf-16le" => {
            let (bytes, little_endian) = match (charset, bytes.as_ref()) {
                ("utf-16", [0xFF, 0xFE, rest @ ..]) => (rest, true),
                ("utf-16", [0xFE, 0xFF, rest @ ..]) => (rest, false),
                (_, bytes) => (bytes, charset == "utf-16le"),
            };
            let (units, tail) = bytes.as_chunks::<2>();
            let units = units.iter().map(|&unit| {
                if little_endian {
                    u16::from_le_bytes(unit)
                } else {
                    u16::from_be_bytes(unit)
                }
            });
            char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .chain(tail.iter().map(|_| char::REPLACEMENT_CHARACTER))
                .collect()
        }
        _ => return Err(format!("unsupported response charset {charset}").into()),
    };
    Ok(text)
}
