//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/StaticSurfaceTest.kt`.

use std::{fs, path::Path};

use axum::{Router, body::to_bytes, response::Response};
use http::{StatusCode, header};
use plainbase_http::routes::{FrontendBundle, asset_content_type, take_media_range};
use regex::Regex;

#[path = "rest_routing/client.rs"]
pub mod browser_client;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use browser_client::{body_as_text, get};
use support::rest::{BoxError, TestRouteOptions, rest_test};
use support::rest_module::{
    assert_shell_headers, bundle_dir, bundle_top_level, rest_module_client,
};

const HTML: &str = "text/html; charset=UTF-8";

fn static_test(block: impl AsyncFnOnce(Router) -> Result<(), BoxError>) -> Result<(), BoxError> {
    let demo_docs = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ));
    rest_test(
        demo_docs,
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| block(client).await,
    )
}

#[derive(Debug, PartialEq, Eq)]
struct MediaType {
    kind: String,
    subtype: String,
    parameters: Vec<(String, String)>,
}

fn parse_media_type(mut field: &str) -> Option<MediaType> {
    let mut parameters = Vec::new();
    let media = take_media_range(&mut field, |name, value| {
        if !name.is_empty() {
            parameters.push((name.to_ascii_lowercase(), value.to_ascii_lowercase()));
        }
    });
    let (kind, subtype) = media.split_once('/')?;
    field.is_empty().then(|| MediaType {
        kind: kind.trim_ascii().to_ascii_lowercase(),
        subtype: subtype.trim_ascii().to_ascii_lowercase(),
        parameters,
    })
}

fn response_media_type(response: &Response) -> Option<MediaType> {
    parse_media_type(
        response
            .headers()
            .get(header::CONTENT_TYPE)?
            .to_str()
            .ok()?,
    )
}

fn assert_media_type(response: &Response, expected: &str, path: &str) {
    let expected = parse_media_type(expected).expect("expected media type");
    assert_eq!(response_media_type(response), Some(expected), "{path}");
}

#[test]
fn every_top_level_bundle_entry_is_served_or_ledgered_to_its_owning_route() -> Result<(), BoxError>
{
    static_test(async |client| {
        let dir = bundle_dir()?;
        // This test exercises only the directly served entries. The bundle inventory tests prove
        // delegated ownership against registrations and the selected distribution.
        for name in bundle_top_level()?.into_iter().filter(|name| {
            !FrontendBundle::DIRECTORIES.contains(&name.as_str())
                && !FrontendBundle::OWNED_ELSEWHERE
                    .iter()
                    .any(|entry| entry.name == name)
        }) {
            let response = get(&client, &format!("/{name}")).await?;
            assert_eq!(response.status(), StatusCode::OK, "{name}");
            let expected_type = if name == FrontendBundle::SHELL {
                HTML
            } else {
                asset_content_type(&name)
            };
            assert_media_type(&response, expected_type, &name);
            assert_eq!(
                to_bytes(response.into_body(), usize::MAX).await?,
                fs::read(dir.join(&name))?,
                "{name}"
            );
        }
        Ok(())
    })
}

#[test]
fn bundle_directory_files_and_the_shells_hashed_script_are_directly_reachable()
-> Result<(), BoxError> {
    let script_source = Regex::new(r#"src="(/assets/[^"]+\.js)""#)?;
    static_test(async |client| {
        let dir = bundle_dir()?;
        // Serving the correct file as generic binary data would still break the browser.
        let font_path = "/fonts/ibm-plex-sans-400.woff2";
        let font = get(&client, font_path).await?;
        assert_eq!(font.status(), StatusCode::OK);
        assert_media_type(
            &font,
            asset_content_type("ibm-plex-sans-400.woff2"),
            font_path,
        );
        assert_eq!(
            to_bytes(font.into_body(), usize::MAX).await?,
            fs::read(dir.join("fonts/ibm-plex-sans-400.woff2"))?
        );

        let shell = body_as_text(get(&client, "/docs").await?).await?;
        let js_ref = script_source
            .captures(&shell)
            .and_then(|captures| captures.get(1))
            .expect("shell script reference")
            .as_str();
        let script = get(&client, js_ref).await?;
        assert_eq!(script.status(), StatusCode::OK);
        assert_media_type(&script, asset_content_type(js_ref), js_ref);
        let relative = js_ref
            .strip_prefix("/assets/")
            .expect("bundle asset reference");
        assert_eq!(
            to_bytes(script.into_body(), usize::MAX).await?,
            fs::read(dir.join("assets").join(relative))?
        );
        Ok(())
    })
}

#[test]
fn index_html_is_the_shell_with_html_content_type_and_shell_security_headers()
-> Result<(), BoxError> {
    static_test(async |client| {
        let mut response = get(&client, "/index.html").await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_media_type(&response, HTML, "/index.html");
        let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
        let landing = get(&client, "/docs").await?;
        assert_eq!(bytes, to_bytes(landing.into_body(), usize::MAX).await?);
        assert_shell_headers(&response);
        Ok(())
    })
}

#[test]
fn bundle_directory_traversal_probes_return_json_404_envelopes() -> Result<(), BoxError> {
    let paths: Vec<_> = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/static-surface/traversal.txt"
    ))
    .lines()
    .collect();
    assert_eq!(paths.len(), 5);
    static_test(async |client| {
        for (index, path) in paths.into_iter().enumerate() {
            let response = get(&client, path).await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            let media = response_media_type(&response);
            assert_eq!(
                media
                    .as_ref()
                    .map(|media| (media.kind.as_str(), media.subtype.as_str())),
                Some(("application", "json")),
                "{path}"
            );
            let text = body_as_text(response).await?;
            assert!(!text.contains("<div id=\"root\">"), "{path}");
            if index >= 2 {
                assert!(!text.contains("<configuration>"), "{path}");
                assert!(!text.contains("<!doctype html>"), "{path}");
            }
        }
        Ok(())
    })
}

#[test]
fn spa_owned_routes_serve_the_same_shell_with_shell_security_headers() -> Result<(), BoxError> {
    let paths: Vec<_> = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/static-surface/spa-paths.txt"
    ))
    .lines()
    .collect();
    assert_eq!(paths.len(), 7);
    static_test(async |client| {
        let shell = to_bytes(get(&client, "/docs").await?.into_body(), usize::MAX).await?;
        for path in paths {
            let mut response = get(&client, path).await?;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_media_type(&response, HTML, path);
            let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
            assert_eq!(bytes, shell, "{path}");
            assert_shell_headers(&response);
        }
        Ok(())
    })
}

#[test]
fn spa_route_boundaries_are_404_shell_responses() -> Result<(), BoxError> {
    let paths: Vec<_> = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/static-surface/spa-boundaries.txt"
    ))
    .lines()
    .collect();
    assert_eq!(paths.len(), 8);
    static_test(async |client| {
        for path in paths {
            let mut response = get(&client, path).await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
            let landing = get(&client, "/docs").await?;
            assert_eq!(
                bytes,
                to_bytes(landing.into_body(), usize::MAX).await?,
                "{path}"
            );
            assert_shell_headers(&response);
        }
        Ok(())
    })
}
