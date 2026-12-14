//! Negotiates page representations and serves Markdown responses.

use std::borrow::Cow;

use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderValue, header};
use plainbase_domain::compat;

use super::{CACHE_CONTROL_NO_STORE, PageRepresentation};

/// Mark every outcome of a negotiable route, including a refusal, as varying by Accept.
pub fn append_accept_vary(headers: &mut HeaderMap) {
    headers.append(header::VARY, HeaderValue::from_static("Accept"));
}

pub fn accept_page_representation(
    headers: &HeaderMap,
    default: PageRepresentation,
) -> PageRepresentation {
    let fields = headers.get_all(header::ACCEPT);
    select_page_representation(
        fields
            .iter()
            .map(|field| match std::str::from_utf8(field.as_bytes()) {
                Ok(text) => Cow::Borrowed(text),
                Err(_) => Cow::Owned(compat::decode_to_string(field.as_bytes())),
            }),
        default,
    )
}

/// Use the historical representation on a tie. Wildcards cannot opt a client into Markdown.
pub fn select_page_representation(
    accept_headers: impl IntoIterator<Item = impl AsRef<str>>,
    default: PageRepresentation,
) -> PageRepresentation {
    let mut markdown = None;
    let mut historical = None;
    for header in accept_headers {
        let mut field = header.as_ref();
        while !field.is_empty() {
            let Some(range) = parse_accept_range(&mut field) else {
                continue;
            };
            if range.media_type == "text" && range.subtype == "markdown" {
                range.consider(PageRepresentation::Markdown, &mut markdown);
            }
            range.consider(default, &mut historical);
        }
    }
    let quality = |best: Option<(u8, u16)>| best.map_or(0, |(_, quality)| quality);
    if quality(markdown) > quality(historical) {
        PageRepresentation::Markdown
    } else {
        default
    }
}

/// Indexed source is uncacheable until it has its own representation-specific validator.
pub fn markdown_cache_headers(headers: &mut HeaderMap) {
    headers.append(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL_NO_STORE),
    );
}

/// Send the indexed text as UTF-8 without passing it through the JSON encoder.
pub fn respond_markdown(markdown: String) -> Response {
    let mut response = (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/markdown; charset=UTF-8"),
            ),
            (header::CONTENT_LENGTH, HeaderValue::from(markdown.len())),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        markdown,
    )
        .into_response();
    markdown_cache_headers(response.headers_mut());
    response
}

struct AcceptRange {
    media_type: String,
    subtype: String,
    charset: Option<String>,
    quality: u16,
}

impl AcceptRange {
    fn consider(&self, offered: PageRepresentation, best: &mut Option<(u8, u16)>) {
        if (self.media_type != "*" && self.media_type != offered.r#type())
            || (self.subtype != "*" && self.subtype != offered.subtype())
            || self.charset.as_ref().is_some_and(|charset| {
                !offered
                    .parameters()
                    .contains(&("charset", charset.as_str()))
            })
        {
            return;
        }
        let specificity = match (self.media_type.as_str(), self.subtype.as_str()) {
            ("*", "*") => 0,
            (_, "*") => 1,
            _ => 2 + u8::from(self.charset.is_some()),
        };
        // Field order is significant only when specificity is equal. Keep the first such range.
        if best.is_none_or(|(current, _)| specificity > current) {
            *best = Some((specificity, self.quality));
        }
    }
}

fn parse_accept_range(field: &mut &str) -> Option<AcceptRange> {
    let mut quality = None;
    let mut charset = None;
    let mut eligible = true;
    let media = take_media_range(field, |name, value| {
        if name.eq_ignore_ascii_case("q") && quality.is_none() {
            quality = parse_quality(value);
            eligible &= quality.is_some();
        } else if name.eq_ignore_ascii_case("charset") && charset.is_none() {
            charset = Some(compat::lowercase(value));
        } else if !name.is_empty() {
            eligible = false;
        }
    });

    let (media_type, subtype) = media.split_once('/')?;
    let media_type = compat::trim(media_type);
    let subtype = compat::trim(subtype);
    if !eligible || media_type.is_empty() || subtype.is_empty() {
        return None;
    }
    Some(AcceptRange {
        media_type: compat::lowercase(media_type),
        subtype: compat::lowercase(subtype),
        charset,
        quality: quality.unwrap_or(1000),
    })
}

/// Consume one media range and pass each parsed parameter to the callback.
pub fn take_media_range<'a>(field: &mut &'a str, mut parameter: impl FnMut(&str, &str)) -> &'a str {
    let media = take_until(field, &[',', ';']);
    while let Some(rest) = field.strip_prefix(';') {
        *field = rest;
        let name = compat::trim(take_until(field, &[',', ';', '=']));
        let value = field.strip_prefix('=').map(|rest| {
            *field = rest;
            parameter_value(field)
        });
        parameter(name, value.as_deref().unwrap_or_default());
    }
    *field = field.strip_prefix(',').unwrap_or(field);
    media
}

fn take_until<'a>(field: &mut &'a str, delimiters: &[char]) -> &'a str {
    let end = field.find(delimiters).unwrap_or(field.len());
    let (token, rest) = field.split_at(end);
    *field = rest;
    token
}

fn parameter_value<'a>(field: &mut &'a str) -> Cow<'a, str> {
    // Quotes are recognized only directly after '='. Delimiters inside a quoted value are data.
    let Some(mut quoted) = field.strip_prefix('"') else {
        return Cow::Borrowed(compat::trim(take_until(field, &[',', ';'])));
    };
    let mut value = String::new();
    while let Some(character) = quoted.chars().next() {
        quoted = &quoted[character.len_utf8()..];
        match character {
            '"' if quoted.trim_start_matches(' ').starts_with([',', ';'])
                || quoted.trim_start_matches(' ').is_empty() =>
            {
                *field = quoted.trim_start_matches(' ');
                return Cow::Owned(value);
            }
            // The header parser unescapes backslashes only when more than two UTF-16 units follow.
            '\\' if quoted.encode_utf16().take(3).count() == 3 => {
                if let Some(escaped) = quoted.chars().next() {
                    value.push(escaped);
                    quoted = &quoted[escaped.len_utf8()..];
                }
            }
            _ => value.push(character),
        }
    }
    // An unclosed quote consumes the rest of this field and keeps the opening quote in the value.
    *field = "";
    value.insert(0, '"');
    Cow::Owned(value)
}

fn parse_quality(value: &str) -> Option<u16> {
    let (integer, fraction) = value.split_once('.').unwrap_or((value, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    // A valid qvalue has at most three decimal places, so comparison needs no floating point.
    match integer {
        "1" if fraction.bytes().all(|digit| digit == b'0') => Some(1000),
        "0" => Some(
            fraction
                .bytes()
                .zip([100, 10, 1])
                .map(|(digit, place)| u16::from(digit - b'0') * place)
                .sum(),
        ),
        _ => None,
    }
}
