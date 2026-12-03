use axum::response::Response;
use http::header;
use plainbase_domain::compat;
use plainbase_http::routes::take_media_range;
use serde_json::Value;

use crate::read_assertions::primitive_content;

pub const LIGHT_RESOURCE: &str = "_plainbase/plainbase-theme-light.css";
pub const DARK_RESOURCE: &str = "_plainbase/plainbase-theme-dark.css";

pub fn has_media_type(response: &Response, expected_type: &str, expected_subtype: &str) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|mut field| {
            let media = take_media_range(&mut field, |_, _| {});
            if !field.is_empty() {
                return None;
            }
            media.split_once('/')
        })
        .is_some_and(|(kind, subtype)| {
            compat::trim(kind).eq_ignore_ascii_case(expected_type)
                && compat::trim(subtype).eq_ignore_ascii_case(expected_subtype)
        })
}

pub fn contains_fallback(bytes: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || bytes.windows(needle.len()).any(|window| window == needle)
}

pub fn error_code(bytes: &[u8]) -> Option<String> {
    let body: Value = serde_json::from_str(&compat::decode_to_string(bytes)).ok()?;
    let code = body.get("error")?.get("code")?;
    (!code.is_array() && !code.is_object()).then(|| primitive_content(code).into_owned())
}

pub fn header_values(response: &Response, name: header::HeaderName) -> Vec<&header::HeaderValue> {
    response.headers().get_all(name).iter().collect()
}
