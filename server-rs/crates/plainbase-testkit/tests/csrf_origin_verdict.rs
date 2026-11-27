//! Proxy termination rewrites ports. These cases exercise the secondary verdict with a
//! controlled socket peer while the synchronizer or double-submit token remains load-bearing.

use http::{HeaderMap, HeaderName, HeaderValue};
use plainbase_http::{CsrfGuard, CsrfOutcome, OriginRequest};

fn optional(field: &str) -> Option<&str> {
    (field != "-").then_some(field)
}

fn check(name: &str) {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/csrf-origin/verdicts.tsv"
    ));
    assert_eq!(fixture.lines().count(), 9);
    let mut matching = fixture
        .lines()
        .filter(|row| row.split_once('\t').is_some_and(|(case, _)| case == name));
    let fields: Vec<_> = matching.next().unwrap().split('\t').collect();
    assert!(matching.next().is_none(), "duplicate verdict case {name}");
    let [
        _,
        origin,
        forwarded_host,
        proto,
        peer,
        request_host,
        request_port,
        expected,
    ] = fields.as_slice()
    else {
        panic!("invalid verdict fixture row {name}");
    };
    let proto: Vec<_> = optional(proto).map(str::to_owned).into_iter().collect();
    assert_eq!(
        CsrfGuard::origin_verdict(
            optional(origin),
            optional(forwarded_host),
            &proto,
            peer,
            request_host,
            request_port.parse().unwrap(),
            &["172.31.7.0/24".to_owned()],
        ),
        expected.parse::<bool>().unwrap(),
        "{name}"
    );
}

#[test]
fn an_absent_origin_referer_is_allowed_fail_closed_when_present() {
    check("absent");
}

#[test]
fn a_malformed_present_origin_is_rejected() {
    check("malformed");
}

#[test]
fn malformed_escape_after_a_leading_query_delimiter_is_cross_origin() {
    let mut headers = HeaderMap::new();
    headers.insert("origin", HeaderValue::from_static("?=%zz"));
    let request = OriginRequest {
        headers: &headers,
        socket_peer: "127.0.0.1",
        request_host: "localhost",
        request_port: 80,
        trusted_proxy_cidrs: &[],
    };
    assert_eq!(
        CsrfGuard::validate_origin(&request),
        CsrfOutcome::CrossOrigin
    );
}

#[test]
fn behind_a_trusted_proxy_origin_matching_x_forwarded_host_https_is_accepted_port_agnostically() {
    check("proxy");
}

#[test]
fn behind_a_trusted_proxy_an_x_forwarded_host_carrying_an_explicit_443_still_matches_port_agnostically()
 {
    check("proxy_with_port");
}

#[test]
fn behind_a_trusted_proxy_a_cross_origin_origin_not_the_x_forwarded_host_is_rejected() {
    check("proxy_wrong_host");
}

#[test]
fn behind_a_trusted_proxy_an_http_origin_with_x_forwarded_proto_https_is_a_scheme_mismatch_rejected()
 {
    check("proxy_wrong_scheme");
}

#[test]
fn x_forwarded_host_from_a_non_allowlisted_peer_is_ignored_the_strict_host_port_compare_applies() {
    check("untrusted");
}

#[test]
fn a_direct_request_with_a_matching_host_port_is_accepted_the_original_strict_path() {
    check("direct");
}

#[test]
fn a_direct_request_with_a_mismatched_host_is_rejected_cross_origin() {
    check("direct_wrong_host");
}

fn for_each_cio_origin_case(mut check: impl FnMut(&str, OriginRequest<'_>, CsrfOutcome)) {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/csrf-origin/wire.tsv"
    ));
    assert_eq!(fixture.lines().count(), 20);
    let cidrs = ["127.0.0.1/32".to_owned()];
    for row in fixture.lines() {
        let fields: Vec<_> = row.split('\t').collect();
        let [case, origin, referer, forwarded_host, expected] = fields.as_slice() else {
            panic!("invalid CIO fixture row {row}");
        };
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        for (name, value) in [
            ("origin", origin),
            ("referer", referer),
            ("x-forwarded-host", forwarded_host),
        ] {
            if let Some(value) = optional(value) {
                headers.insert(
                    HeaderName::from_static(name),
                    HeaderValue::from_str(value).unwrap(),
                );
            }
        }
        let request = OriginRequest {
            headers: &headers,
            socket_peer: "127.0.0.1",
            request_host: "127.0.0.1",
            request_port: 47184,
            trusted_proxy_cidrs: &cidrs,
        };
        let expected = if expected.parse::<bool>().unwrap() {
            CsrfOutcome::Ok
        } else {
            CsrfOutcome::CrossOrigin
        };
        check(case, request, expected);
    }
}

#[test]
fn origin_and_referer_verdicts_match_the_captured_cio_requests() {
    for_each_cio_origin_case(|case, request, expected| {
        assert_eq!(CsrfGuard::validate_origin(&request), expected, "{case}");
    });
}

#[test]
fn rust_synchronizer_token_is_checked_before_origin() {
    for_each_cio_origin_case(|case, request, expected| {
        let mut headers = request.headers.clone();
        headers.insert(
            "x-csrf-token",
            HeaderValue::from_static("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        );
        let request = OriginRequest {
            headers: &headers,
            ..request
        };
        assert_eq!(CsrfGuard::validate(&request, &[0; 32]), expected, "{case}");
        assert_eq!(
            CsrfGuard::validate(&request, &[1; 32]),
            CsrfOutcome::TokenMismatch,
            "{case}"
        );
    });
}
