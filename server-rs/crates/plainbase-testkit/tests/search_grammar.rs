//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SearchGrammarTest.kt`.
//!
//! Pin route acceptance and decoding separately from the exact error envelopes in the search
//! goldens. The route trims queries before checking their UTF-16 length, accepts both endpoints
//! of the pagination ranges, decodes `+` as a space in queries, and ignores unknown parameters.

use std::{net::Ipv4Addr, path::Path, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode};
use plainbase_domain::kt;
use plainbase_domain::root::{RootName, UnavailableCause};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::{RawObject, primitive_int, raw_primitive_content};
use support::rest::{BoxError, RestHarness, TestRouteOptions, rest_test};
use support::rest_module::{rest_module_client, wire_server};

const INVALID_ROOT_QUERIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search-grammar/invalid-root-queries.txt"
));
const OPERATOR_QUERIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search-grammar/operator-queries.txt"
));
const MALFORMED_TARGETS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search-grammar/malformed-targets.txt"
));

/// Assert a successful response and decode its body as a JSON object.
pub async fn json_body(response: Response) -> Result<RawObject, BoxError> {
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[test]
fn primitive_conversions_accept_json_strings_and_literals() -> Result<(), BoxError> {
    let values: RawObject = serde_json::from_str(
        r#"{"quoted":"20","integer":20,"exponent":2e1,"fraction":20.0,"flag":true,"string_flag":"true"}"#,
    )?;
    for field in ["quoted", "integer", "exponent"] {
        assert_eq!(primitive_int(&values[field]), Some(20));
    }
    assert_eq!(primitive_int(&values["fraction"]), None);
    for field in ["flag", "string_flag"] {
        assert_eq!(raw_primitive_content(&values[field]), "true");
    }
    Ok(())
}

fn grammar_test(
    block: impl AsyncFnOnce(Router, &RestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    rest_test(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/demo-docs"
        )),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        block,
    )
}

async fn get_search(client: &Router, query: &str) -> Result<Response, BoxError> {
    let request = Request::get(format!("/api/v1/search?{query}")).body(Body::empty())?;
    Ok(client.clone().oneshot(request).await?)
}

async fn assert_invalid_root(client: &Router, query: &str) -> Result<(), BoxError> {
    let response = get_search(client, query).await?;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    let body = std::str::from_utf8(&bytes)?;
    assert!(body.contains("invalid_root"), "{query}: {body}");
    Ok(())
}

#[test]
fn search_rejects_an_unregistered_root_instead_of_returning_global_matches() -> Result<(), BoxError>
{
    grammar_test(async |client, _| {
        assert_invalid_root(&client, "q=deploy&root=missing-space").await
    })
}

#[test]
fn root_syntax_is_validated_and_an_unavailable_scoped_root_is_not_an_empty_search()
-> Result<(), BoxError> {
    grammar_test(async |client, harness| {
        assert_eq!(INVALID_ROOT_QUERIES.lines().count(), 3);
        for query in INVALID_ROOT_QUERIES.lines() {
            assert_invalid_root(&client, query).await?;
        }
        assert_eq!(
            get_search(&client, "q=deploy&root=%64ocs").await?.status(),
            StatusCode::OK
        );
        harness
            .index
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);
        assert_eq!(
            get_search(&client, "q=deploy&root=docs").await?.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            get_search(&client, "q=deploy").await?.status(),
            StatusCode::OK
        );
        Ok(())
    })
}

#[test]
fn q_boundary_512_utf_16_code_units_is_accepted_513_is_rejected_a1() -> Result<(), BoxError> {
    grammar_test(async |client, _| {
        let ok = json_body(get_search(&client, &format!("q={}", "a".repeat(512))).await?).await?;
        assert_eq!(
            raw_primitive_content(&ok["query"]).encode_utf16().count(),
            512
        );
        assert_eq!(
            get_search(&client, &format!("q={}", "a".repeat(513)))
                .await?
                .status(),
            StatusCode::BAD_REQUEST
        );
        Ok(())
    })
}

#[test]
fn q_is_trimmed_before_validation_and_echoed_trimmed_a2_query_field() -> Result<(), BoxError> {
    grammar_test(async |client, _| {
        let body = json_body(get_search(&client, "q=%20deploy%20").await?).await?;
        assert_eq!(raw_primitive_content(&body["query"]), "deploy");
        Ok(())
    })
}

#[test]
fn a_plus_in_q_decodes_to_a_space_form_encoding_adjudicated_and_frozen_a1() -> Result<(), BoxError>
{
    grammar_test(async |client, _| {
        let body = json_body(get_search(&client, "q=incident+runbook").await?).await?;
        assert_eq!(raw_primitive_content(&body["query"]), "incident runbook");
        Ok(())
    })
}

#[test]
fn limit_range_is_1_100_inclusive_with_default_20_offset_is_0_10000_inclusive_with_default_0_a1()
-> Result<(), BoxError> {
    grammar_test(async |client, _| {
        let defaults = json_body(get_search(&client, "q=deploy").await?).await?;
        assert_eq!(primitive_int(&defaults["limit"]), Some(20));
        assert_eq!(primitive_int(&defaults["offset"]), Some(0));

        let floor = json_body(get_search(&client, "q=deploy&limit=1&offset=0").await?).await?;
        assert_eq!(primitive_int(&floor["limit"]), Some(1));
        assert_eq!(primitive_int(&floor["offset"]), Some(0));
        Ok(())
    })
}

#[test]
fn limit_offset_ceilings_are_accepted_exactly_limit_100_offset_10000() -> Result<(), BoxError> {
    grammar_test(async |client, _| {
        let body = json_body(get_search(&client, "q=deploy&limit=100&offset=10000").await?).await?;
        assert_eq!(primitive_int(&body["limit"]), Some(100));
        assert_eq!(primitive_int(&body["offset"]), Some(10_000));
        Ok(())
    })
}

#[test]
fn a_repeated_q_takes_the_first_value_pinned_de_facto_behavior() -> Result<(), BoxError> {
    grammar_test(async |client, _| {
        let body = json_body(get_search(&client, "q=alpha&q=beta").await?).await?;
        assert_eq!(raw_primitive_content(&body["query"]), "alpha");
        Ok(())
    })
}

#[test]
fn lenient_int_forms_pinned_de_facto_behavior_of_the_strict_integer_rule() -> Result<(), BoxError> {
    grammar_test(async |client, _| {
        // The integer parser accepts a leading zero and a literal sign.
        let leading_zero = json_body(get_search(&client, "q=deploy&limit=020").await?).await?;
        assert_eq!(primitive_int(&leading_zero["limit"]), Some(20));
        let sign = json_body(get_search(&client, "q=deploy&limit=%2B20").await?).await?;
        assert_eq!(primitive_int(&sign["limit"]), Some(20));

        // Form decoding turns a raw plus into a leading space, which the integer parser refuses.
        assert_eq!(
            get_search(&client, "q=deploy&limit=+20").await?.status(),
            StatusCode::BAD_REQUEST
        );
        Ok(())
    })
}

#[test]
fn the_512_unit_limit_measures_the_trimmed_q_trailing_whitespace_beyond_512_raw_units_is_fine()
-> Result<(), BoxError> {
    grammar_test(async |client, _| {
        // The decoded value is 515 units and trims to exactly the 512-unit ceiling.
        let query = format!("q={}%20%20%20", "a".repeat(512));
        let body = json_body(get_search(&client, &query).await?).await?;
        assert_eq!(
            raw_primitive_content(&body["query"]).encode_utf16().count(),
            512
        );
        Ok(())
    })
}

#[test]
fn unknown_parameters_are_ignored_additive_evolution_a1() -> Result<(), BoxError> {
    grammar_test(async |client, _| {
        let body = json_body(get_search(&client, "q=deploy&syntax=lucene&foo=bar").await?).await?;
        assert_eq!(raw_primitive_content(&body["query"]), "deploy");
        Ok(())
    })
}

#[test]
fn operator_characters_in_q_are_plain_text_never_an_engine_syntax_error_a1_forever_rule()
-> Result<(), BoxError> {
    grammar_test(async |client, _| {
        // Use query-encoded values so the percent sign, controls, and Unicode reach search as text.
        // FTS operators in that text must never become engine syntax.
        assert_eq!(OPERATOR_QUERIES.lines().count(), 10);
        for query in OPERATOR_QUERIES.lines() {
            let response = get_search(&client, &format!("q={query}")).await?;
            assert_eq!(response.status(), StatusCode::OK, "q={query}");
        }
        Ok(())
    })
}

#[test]
fn raw_malformed_percent_escapes_in_the_query_string_answer_400_invalid_query_never_a_500_a6_lone_rule()
-> Result<(), BoxError> {
    assert_eq!(MALFORMED_TARGETS.lines().count(), 7);
    wire_server(async |port| {
        for target in MALFORMED_TARGETS.lines() {
            // Send the literal target so client URL handling cannot repair it. Even an unknown
            // key or a non-search route must get the shared malformed-query refusal.
            let response = timeout(Duration::from_secs(5), async {
                let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
                socket
                    .write_all(
                        format!(
                            "GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await?;
                let mut bytes = Vec::new();
                socket.read_to_end(&mut bytes).await?;
                Ok::<_, std::io::Error>(bytes)
            })
            .await??;
            let response = kt::decode_to_string(&response);
            assert!(
                kt::lines(&response)
                    .next()
                    .is_some_and(|line| line.contains(" 400 ")),
                "{target}: {response}"
            );
            assert!(
                response.contains("\"code\":\"invalid_query\""),
                "{target}: {response}"
            );
            assert!(!response.contains("internal_error"), "{target}: {response}");
        }
        Ok(())
    })
}
