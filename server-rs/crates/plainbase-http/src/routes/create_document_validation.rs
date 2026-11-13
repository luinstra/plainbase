//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/CreateDocumentValidation.kt`.

use plainbase_domain::kt;

/// Shared typed-creation validation. Header fields refuse ISO controls, noncharacters U+FFFE/U+FFFF,
/// separators U+2028/U+2029 and unpaired surrogates. Format characters (joiners and bidi) remain legal.
/// Separator rejection is producer interoperability policy, rather than a YAML validity rule.
/// Bodies only refuse unpaired surrogates, which UTF-8 would replace. Legacy null type bypasses this.
/// Inputs are UTF-16 so escaped JSON lone surrogates can reach this seam without prior replacement.
pub fn invalid_typed_create_field(
    title: &[u16],
    slug: Option<&[u16]>,
    r#type: &[u16],
    body: Option<&[u16]>,
) -> Option<&'static str> {
    // hazard 5: Kotlin blank includes U+001C..U+001F and excludes U+0085; use the shared JDK set.
    if r#type
        .iter()
        .all(|&unit| char::from_u32(u32::from(unit)).is_some_and(kt::is_whitespace))
    {
        Some("type")
    } else if has_invalid_header_unicode(title) {
        Some("title")
    } else if slug.is_some_and(has_invalid_header_unicode) {
        Some("slug")
    } else if has_invalid_header_unicode(r#type) {
        Some("type")
    } else if body.is_some_and(has_unpaired_surrogate) {
        Some("body")
    } else {
        None
    }
}

fn has_invalid_header_unicode(value: &[u16]) -> bool {
    value.iter().any(|&unit| {
        matches!(unit, 0x0000..=0x001f | 0x007f..=0x009f | 0xfffe | 0xffff | 0x2028 | 0x2029)
    }) || has_unpaired_surrogate(value)
}

fn has_unpaired_surrogate(value: &[u16]) -> bool {
    // hazard 1: Kotlin indexes UTF-16 units; decoding those same units rejects every unpaired surrogate.
    char::decode_utf16(value.iter().copied()).any(|decoded| decoded.is_err())
}
