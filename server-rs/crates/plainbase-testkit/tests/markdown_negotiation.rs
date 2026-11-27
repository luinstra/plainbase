//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/routes/MarkdownNegotiationTest.kt`.

use plainbase_http::routes::{PageRepresentation, select_page_representation};

type Case<'a> = (&'a str, Vec<String>, &'a str, &'a str);

fn assert_case(name: &str) {
    let cases: Vec<Case<'_>> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/markdown-negotiation/cases.json"
    )))
    .unwrap();
    assert_eq!(cases.len(), 25);
    let (_, headers, json, html) = cases
        .into_iter()
        .find(|(case_name, ..)| *case_name == name)
        .unwrap_or_else(|| panic!("missing negotiation case {name}"));

    assert_eq!(
        select_page_representation(&headers, PageRepresentation::Json),
        representation(json),
        "{name} with JSON as the default"
    );
    assert_eq!(
        select_page_representation(&headers, PageRepresentation::Html),
        representation(html),
        "{name} with HTML as the default"
    );
}

fn representation(name: &str) -> PageRepresentation {
    match name {
        "JSON" => PageRepresentation::Json,
        "HTML" => PageRepresentation::Html,
        "MARKDOWN" => PageRepresentation::Markdown,
        _ => panic!("unknown fixture representation {name}"),
    }
}

#[test]
fn should_resolve_missing() {
    assert_case("missing");
}

#[test]
fn should_resolve_wildcard_only() {
    assert_case("wildcard only");
}

#[test]
fn should_resolve_text_wildcard_does_not_enable_markdown() {
    assert_case("text wildcard does not enable markdown");
}

#[test]
fn should_resolve_standalone_text_wildcard_stays_the_default() {
    assert_case("standalone text wildcard stays the default");
}

#[test]
fn should_resolve_markdown_alone() {
    assert_case("markdown alone");
}

#[test]
fn should_resolve_markdown_and_default_tie() {
    assert_case("markdown and default tie");
}

#[test]
fn should_resolve_markdown_beats_lower_quality_default() {
    assert_case("markdown beats lower quality default");
}

#[test]
fn should_resolve_zero_markdown_cannot_use_a_wildcard() {
    assert_case("zero markdown cannot use a wildcard");
}

#[test]
fn should_resolve_specific_markdown_beats_a_zero_json_default_and_broad_wildcard() {
    assert_case("specific markdown beats a zero JSON default and broad wildcard");
}

#[test]
fn should_resolve_unsupported_markdown_charset() {
    assert_case("unsupported markdown charset");
}

#[test]
fn should_resolve_unsupported_markdown_parameter_is_ineligible() {
    assert_case("unsupported markdown parameter is ineligible");
}

#[test]
fn should_resolve_invalid_quality_is_ineligible() {
    assert_case("invalid quality is ineligible");
}

#[test]
fn should_resolve_out_of_range_quality_is_ineligible() {
    assert_case("out-of-range quality is ineligible");
}

#[test]
fn should_resolve_excess_precision_is_ineligible() {
    assert_case("excess precision is ineligible");
}

#[test]
fn should_resolve_uppercase_quality_name_works() {
    assert_case("uppercase quality name works");
}

#[test]
fn should_resolve_uppercase_zero_quality_vetoes_markdown() {
    assert_case("uppercase zero quality vetoes markdown");
}

#[test]
fn should_resolve_zero_and_one_with_empty_decimal_work() {
    assert_case("zero and one with empty decimal work");
}

#[test]
fn should_resolve_mixed_quality_names_duplicate_is_ineligible() {
    assert_case("mixed quality names duplicate is ineligible");
}

#[test]
fn should_resolve_repeated_fields_are_combined() {
    assert_case("repeated fields are combined");
}

#[test]
fn should_resolve_identical_ranges_use_first_occurrence() {
    assert_case("identical ranges use first occurrence");
}

#[test]
fn should_resolve_specific_zero_quality_beats_text_wildcard() {
    assert_case("specific zero quality beats text wildcard");
}

#[test]
fn should_resolve_utf_8_parameter_specificity_beats_an_unparameterized_range() {
    assert_case("UTF-8 parameter specificity beats an unparameterized range");
}

#[test]
fn should_resolve_markdown_and_wildcard_tie_favors_default() {
    assert_case("markdown and wildcard tie favors default");
}

#[test]
fn should_resolve_quoted_utf_8_charset_matches() {
    assert_case("quoted UTF-8 charset matches");
}

#[test]
fn should_resolve_realistic_browser_accept_stays_html() {
    assert_case("realistic browser accept stays HTML");
}
