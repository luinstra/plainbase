//! Cache headers on shell responses, redirects, and static bundle assets.

use std::path::Path;

use http::{HeaderValue, StatusCode, header};
use plainbase_config::AuthMode;
use regex::Regex;

#[path = "rest_routing/client.rs"]
pub mod browser_client;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use browser_client::{body_as_text, get, get_with_accept};
use support::rest::{BoxError, TestRouteOptions, rest_test};
use support::rest_module::{assert_shell_cache_policy, rest_module_client};

const DEMO_DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/demo-docs");

pub fn shell_cases() -> [&'static str; 13] {
    fixture_lines(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/shell-cache-policy/shells.tsv"
    )))
}

pub fn redirect_cases() -> [&'static str; 2] {
    fixture_lines(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/shell-cache-policy/redirects.tsv"
    )))
}

pub fn static_paths() -> [&'static str; 2] {
    fixture_lines(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/shell-cache-policy/static.txt"
    )))
}

fn fixture_lines<const N: usize>(fixture: &'static str) -> [&'static str; N] {
    fixture
        .lines()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap_or_else(|lines: Vec<_>| panic!("expected {N} fixture cases, found {}", lines.len()))
}

#[test]
fn path_serves_a_shell_with_exactly_one_no_cache_and_no_validators() -> Result<(), BoxError> {
    for case in shell_cases() {
        let (path, status) = case
            .split_once('\t')
            .ok_or("expected shell path and status")?;
        let status = StatusCode::from_bytes(status.as_bytes())?;
        rest_test(
            Path::new(DEMO_DOCS),
            |_| Ok(()),
            TestRouteOptions::default(),
            rest_module_client,
            async |client, _| {
                let response = get(&client, path).await?;
                assert_eq!(response.status(), status, "{path}");
                assert_shell_cache_policy(&response);
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn the_bare_root_remains_a_no_cache_shell_when_markdown_is_requested() -> Result<(), BoxError> {
    rest_test(
        Path::new(DEMO_DOCS),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let response = get_with_accept(&client, "/docs", Some("text/markdown")).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_shell_cache_policy(&response);
            Ok(())
        },
    )
}

#[test]
fn an_anonymous_document_request_in_enforced_builtin_mode_serves_a_no_cache_shell()
-> Result<(), BoxError> {
    rest_test(
        Path::new(DEMO_DOCS),
        |_| Ok(()),
        TestRouteOptions {
            enforced: true,
            auth_mode: AuthMode::Builtin,
            ..TestRouteOptions::default()
        },
        rest_module_client,
        async |client, _| {
            let api = get(&client, "/api/v1/pages/by-path/docs/guides/deploy-guide").await?;
            assert_eq!(api.status(), StatusCode::UNAUTHORIZED);
            let response = get(&client, "/docs/guides/deploy-guide").await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_shell_cache_policy(&response);
            Ok(())
        },
    )
}

#[test]
fn path_redirects_without_cache_control() -> Result<(), BoxError> {
    for case in redirect_cases() {
        let (path, rest) = case.split_once('\t').ok_or("expected redirect path")?;
        let (status, location) = rest
            .split_once('\t')
            .ok_or("expected redirect status and location")?;
        let status = StatusCode::from_bytes(status.as_bytes())?;
        rest_test(
            Path::new(DEMO_DOCS),
            |_| Ok(()),
            TestRouteOptions::default(),
            rest_module_client,
            async |client, _| {
                let response = get(&client, path).await?;
                assert_eq!(response.status(), status, "{path}");
                assert_eq!(response.headers()[header::LOCATION], location, "{path}");
                assert!(
                    !response.headers().contains_key(header::CACHE_CONTROL),
                    "{path}"
                );
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn an_alias_redirect_is_not_stored_by_browsers() -> Result<(), BoxError> {
    rest_test(
        Path::new(DEMO_DOCS),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let response = get(&client, "/docs/old/deployment").await?;
            assert_eq!(response.status(), StatusCode::MOVED_PERMANENTLY);
            assert_eq!(
                response.headers()[header::LOCATION],
                "/docs/guides/deploy-guide"
            );
            assert_eq!(
                response.headers().get(header::CACHE_CONTROL),
                Some(&HeaderValue::from_static("no-store"))
            );
            Ok(())
        },
    )
}

#[test]
fn path_is_served_without_cache_control() -> Result<(), BoxError> {
    for path in static_paths() {
        rest_test(
            Path::new(DEMO_DOCS),
            |_| Ok(()),
            TestRouteOptions::default(),
            rest_module_client,
            async |client, _| {
                let response = get(&client, path).await?;
                assert_eq!(response.status(), StatusCode::OK, "{path}");
                assert!(
                    !response.headers().contains_key(header::CACHE_CONTROL),
                    "{path}"
                );
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn the_shells_hashed_script_is_served_without_cache_control() -> Result<(), BoxError> {
    rest_test(
        Path::new(DEMO_DOCS),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let shell = body_as_text(get(&client, "/docs").await?).await?;
            let script = Regex::new(r#"src="(/assets/[^"]+\.js)""#)?;
            let (_, [src]) = script
                .captures(&shell)
                .ok_or("expected a shell script reference")?
                .extract();
            let response = get(&client, src).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert!(!response.headers().contains_key(header::CACHE_CONTROL));
            Ok(())
        },
    )
}
