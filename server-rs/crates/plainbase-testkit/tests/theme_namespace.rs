//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ThemeNamespaceTest.kt`.

use std::fs::{self, File};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Method, Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::theming::{ThemeLeaf, ThemeSelection};
use plainbase_fs::{LocalThemeStylesheets, close_file};
use plainbase_http::routes::{
    EmbeddedFrontend, X_CONTENT_TYPE_OPTIONS, bundle_resource_bytes, embedded_theme_builtins,
};
use plainbase_testkit::IndexHarness;
use tower::ServiceExt;

#[path = "browser_support/noop_search.rs"]
mod noop_search;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
#[path = "browser_support/theme_response.rs"]
mod theme_response;

use noop_search::noop_search_provider;
use read_assertions::assert_utf8_media_type;
use support::rest::{BoxError, TestRouteOptions, rest_test, test_route_context};
use support::rest_module::{assert_shell_cache_policy, bundle_dir, rest_module_client};
use support::rest_multiroot::finish_rest_fixture;
use theme_response::{
    DARK_RESOURCE, LIGHT_RESOURCE, contains_fallback, error_code, has_media_type, header_values,
};

const DEMO_DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/demo-docs");
pub const AUTH_MODES: [AuthMode; 3] = [AuthMode::Off, AuthMode::Builtin, AuthMode::Proxy];
pub const NAMESPACE_METHODS: [Method; 5] = [
    Method::GET,
    Method::POST,
    Method::PUT,
    Method::DELETE,
    Method::HEAD,
];
pub const ALL_METHODS: [Method; 7] = [
    Method::GET,
    Method::POST,
    Method::PUT,
    Method::DELETE,
    Method::HEAD,
    Method::PATCH,
    Method::OPTIONS,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeResponseFamily {
    InvalidPath,
    NotFound,
    NamespaceNotFound,
    ShellNotFound,
    ShellOk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedThemeFamily {
    NamespaceNotFound,
    SelectedCss,
    MethodNotAllowed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeNamespaceBytes {
    pub needles: [Vec<u8>; 4],
    pub paper: &'static [u8],
}

// Read-only cases can use the same router and index within one auth mode.
pub fn theme_namespace_test(
    mode: AuthMode,
    block: impl AsyncFnOnce(Router, ThemeNamespaceBytes) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let data = tempfile::Builder::new()
        .prefix("pb-theme-namespace")
        .tempdir()?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let paper = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/theme-namespace/paper.css"
        ))
        .as_bytes();
        let custom = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/theme-namespace/custom.css"
        ))
        .as_bytes();
        for (name, bytes) in [("paper.css", paper), ("custom.css", custom)] {
            let mut file = File::create(data.path().join(name))?;
            let written = file.write_all(bytes);
            written.and(close_file(file))?;
        }

        let bundle = bundle_dir()?;
        let light = fs::read(bundle.join(LIGHT_RESOURCE))?;
        let dark = fs::read(bundle.join(DARK_RESOURCE))?;
        let fixture = ThemeNamespaceBytes {
            needles: [light, dark, paper.to_vec(), custom.to_vec()],
            paper,
        };
        for needle in &fixture.needles {
            assert!(!needle.is_empty());
        }

        let themes = LocalThemeStylesheets::new(
            data.path().to_owned(),
            ThemeSelection {
                light: Some(
                    ThemeLeaf::of("paper.css").ok_or("invalid theme fixture leaf paper.css")?,
                ),
                dark: None,
            },
            embedded_theme_builtins(&EmbeddedFrontend::embedded())?,
        );
        let options = TestRouteOptions {
            auth_mode: mode,
            enforced: mode != AuthMode::Off,
            proxy_secret: (mode == AuthMode::Proxy).then(|| "theme-namespace-secret".to_owned()),
            themes: Some(Arc::new(themes)),
            ..TestRouteOptions::default()
        };
        let content = Path::new(DEMO_DOCS);
        if mode == AuthMode::Off {
            return rest_test(
                content,
                |_| Ok(()),
                options,
                rest_module_client,
                async |client, _| block(client, fixture).await,
            );
        }

        let harness = IndexHarness::new(content)?;
        let request = catch_unwind(AssertUnwindSafe(|| {
            harness.builder.rebuild()?;
            let parts = test_route_context(&harness, noop_search_provider(), options)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(block(rest_module_client(parts)?, fixture))
        }));
        finish_rest_fixture(request, [harness.close()])
    }));
    // Files are removed after request and index teardown, including when an assertion unwinds.
    data.close()?;
    outcome.unwrap_or_else(|panic| resume_unwind(panic))
}

pub fn assert_no_fallback_leak(response: &Response, bytes: &[u8], needles: &[Vec<u8>]) {
    assert!(
        !has_media_type(response, "text", "css"),
        "not served as CSS"
    );
    assert!(
        !needles
            .iter()
            .any(|needle| contains_fallback(bytes, needle)),
        "no fallback byte run"
    );
}

pub fn assert_encoded_theme_family(
    response: &Response,
    bytes: &[u8],
    method: &Method,
    family: EncodedThemeFamily,
    paper: &[u8],
) {
    assert_eq!(header_values(response, header::CACHE_CONTROL), ["no-store"]);
    assert_eq!(header_values(response, X_CONTENT_TYPE_OPTIONS), ["nosniff"]);
    match family {
        EncodedThemeFamily::NamespaceNotFound => {
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(has_media_type(response, "application", "json"));
            // HEAD retains the response media type while omitting the envelope body.
            if method != Method::HEAD {
                assert_json_family(response, bytes, StatusCode::NOT_FOUND, "not_found");
            }
        }
        EncodedThemeFamily::SelectedCss => {
            assert_eq!(response.status(), StatusCode::OK);
            assert_utf8_media_type(response, "text", "css");
            assert_eq!(bytes, paper);
        }
        EncodedThemeFamily::MethodNotAllowed => {
            assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
            assert_eq!(header_values(response, header::ALLOW), ["GET"]);
        }
    }
}

pub fn assert_json_family(response: &Response, bytes: &[u8], status: StatusCode, code: &str) {
    assert_eq!(response.status(), status);
    assert!(has_media_type(response, "application", "json"));
    assert_eq!(error_code(bytes).as_deref(), Some(code));
}

pub fn assert_theme_family(
    response: &Response,
    bytes: &[u8],
    family: ThemeResponseFamily,
) -> Result<(), BoxError> {
    match family {
        ThemeResponseFamily::InvalidPath => {
            assert_json_family(response, bytes, StatusCode::BAD_REQUEST, "invalid_path");
        }
        ThemeResponseFamily::NotFound => {
            assert_json_family(response, bytes, StatusCode::NOT_FOUND, "not_found");
        }
        ThemeResponseFamily::NamespaceNotFound => {
            assert_json_family(response, bytes, StatusCode::NOT_FOUND, "not_found");
            assert_eq!(header_values(response, header::CACHE_CONTROL), ["no-store"]);
            assert_eq!(header_values(response, X_CONTENT_TYPE_OPTIONS), ["nosniff"]);
        }
        ThemeResponseFamily::ShellNotFound | ThemeResponseFamily::ShellOk => {
            let status = if family == ThemeResponseFamily::ShellOk {
                StatusCode::OK
            } else {
                StatusCode::NOT_FOUND
            };
            assert_eq!(response.status(), status);
            assert_shell_cache_policy(response);
            let shell = bundle_resource_bytes(&EmbeddedFrontend::embedded(), "index.html")
                .ok_or("Missing embedded index.html")?;
            assert_eq!(bytes, shell);
        }
    }
    Ok(())
}

fn fixture_rows<const N: usize>(text: &'static str) -> [&'static str; N] {
    text.lines()
        .collect::<Vec<_>>()
        .try_into()
        .expect("theme namespace fixture row count")
}

pub fn namespace_paths() -> [&'static str; 4] {
    fixture_rows(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-namespace/paths.txt"
    )))
}

pub fn probes() -> [(&'static str, ThemeResponseFamily); 14] {
    fixture_rows(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-namespace/probes.tsv"
    )))
    .map(|row| {
        let (path, family) = row
            .split_once('\t')
            .expect("probe path and response family");
        let family = match family {
            "INVALID_PATH" => ThemeResponseFamily::InvalidPath,
            "NOT_FOUND" => ThemeResponseFamily::NotFound,
            "NAMESPACE_NOT_FOUND" => ThemeResponseFamily::NamespaceNotFound,
            "SHELL_NOT_FOUND" => ThemeResponseFamily::ShellNotFound,
            "SHELL_OK" => ThemeResponseFamily::ShellOk,
            _ => panic!("unknown probe response family: {family}"),
        };
        (path, family)
    })
}

pub fn neighbours() -> [&'static str; 8] {
    fixture_rows(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-namespace/neighbours.txt"
    )))
}

pub fn encoded_paths() -> [&'static str; 3] {
    fixture_rows(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-namespace/encoded.txt"
    )))
}

pub fn encoded_family(path: &str, method: &Method) -> EncodedThemeFamily {
    if path == "/_plainbase/%2e/theme-light.css" {
        EncodedThemeFamily::NamespaceNotFound
    } else if method == Method::GET {
        EncodedThemeFamily::SelectedCss
    } else {
        EncodedThemeFamily::MethodNotAllowed
    }
}

pub fn icon_paths() -> [&'static str; 3] {
    fixture_rows(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-namespace/icons.txt"
    )))
}

#[test]
fn method_path_is_fail_closed() -> Result<(), BoxError> {
    let paths = namespace_paths();
    assert_eq!(AUTH_MODES.len() * NAMESPACE_METHODS.len() * paths.len(), 60);
    for mode in AUTH_MODES {
        theme_namespace_test(mode, async |client, fixture| {
            let cases = NAMESPACE_METHODS
                .iter()
                .flat_map(|method| paths.into_iter().map(move |path| (method, path)));
            for (method, path) in cases {
                let request = Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())?;
                let mut response = client.clone().oneshot(request).await?;
                let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
                assert_no_fallback_leak(&response, &bytes, &fixture.needles);
                assert_eq!(response.status(), StatusCode::NOT_FOUND);
                assert_eq!(
                    header_values(&response, header::CACHE_CONTROL),
                    ["no-store"]
                );
                assert_eq!(
                    header_values(&response, X_CONTENT_TYPE_OPTIONS),
                    ["nosniff"]
                );
                if method != Method::HEAD {
                    assert_json_family(&response, &bytes, StatusCode::NOT_FOUND, "not_found");
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn path_cannot_expose_fallback_bytes() -> Result<(), BoxError> {
    let probes = probes();
    assert_eq!(AUTH_MODES.len() * probes.len(), 42);
    for mode in AUTH_MODES {
        theme_namespace_test(mode, async |client, fixture| {
            for (path, family) in probes {
                let request = Request::get(path).body(Body::empty())?;
                let mut response = client.clone().oneshot(request).await?;
                let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
                assert_no_fallback_leak(&response, &bytes, &fixture.needles);
                assert_theme_family(&response, &bytes, family)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn method_path_is_a_namespace_neighbour() -> Result<(), BoxError> {
    let neighbours = neighbours();
    assert_eq!(AUTH_MODES.len() * ALL_METHODS.len() * neighbours.len(), 168);
    for mode in AUTH_MODES {
        theme_namespace_test(mode, async |client, fixture| {
            let cases = ALL_METHODS
                .iter()
                .flat_map(|method| neighbours.into_iter().map(move |path| (method, path)));
            for (method, path) in cases {
                let request = Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())?;
                let mut response = client.clone().oneshot(request).await?;
                let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
                assert_no_fallback_leak(&response, &bytes, &fixture.needles);
                assert_eq!(response.status(), StatusCode::NOT_FOUND);
                assert_eq!(
                    header_values(&response, header::CACHE_CONTROL),
                    ["no-store"]
                );
                assert_eq!(
                    header_values(&response, X_CONTENT_TYPE_OPTIONS),
                    ["nosniff"]
                );
                if method != Method::HEAD {
                    assert_json_family(&response, &bytes, StatusCode::NOT_FOUND, "not_found");
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn method_path_has_its_observed_encoded_routing_family() -> Result<(), BoxError> {
    let paths = encoded_paths();
    assert_eq!(AUTH_MODES.len() * ALL_METHODS.len() * paths.len(), 63);
    for mode in AUTH_MODES {
        theme_namespace_test(mode, async |client, fixture| {
            let cases = ALL_METHODS
                .iter()
                .flat_map(|method| paths.into_iter().map(move |path| (method, path)));
            for (method, path) in cases {
                let request = Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())?;
                let mut response = client.clone().oneshot(request).await?;
                let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
                assert_encoded_theme_family(
                    &response,
                    &bytes,
                    method,
                    encoded_family(path, method),
                    fixture.paper,
                );
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn the_generic_sheet_has_exact_cache_policy_and_canonical_classpath_bytes() -> Result<(), BoxError>
{
    for mode in AUTH_MODES {
        theme_namespace_test(mode, async |client, _| {
            let request = Request::get("/plainbase-theme-generic.css").body(Body::empty())?;
            let mut response = client.oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_utf8_media_type(&response, "text", "css");
            assert_eq!(
                header_values(&response, X_CONTENT_TYPE_OPTIONS),
                ["nosniff"]
            );
            assert_eq!(
                header_values(&response, header::CACHE_CONTROL),
                ["no-cache"]
            );
            assert!(!response.headers().contains_key(header::ETAG));
            assert!(!response.headers().contains_key(header::LAST_MODIFIED));
            let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
            let bundled =
                bundle_resource_bytes(&EmbeddedFrontend::embedded(), "plainbase-theme-generic.css")
                    .ok_or("Missing embedded plainbase-theme-generic.css")?;
            assert_eq!(bytes, bundled);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn path_keeps_cache_control_absent() -> Result<(), BoxError> {
    let paths = icon_paths();
    assert_eq!(AUTH_MODES.len() * paths.len(), 9);
    for mode in AUTH_MODES {
        theme_namespace_test(mode, async |client, _| {
            for path in paths {
                let response = client
                    .clone()
                    .oneshot(Request::get(path).body(Body::empty())?)
                    .await?;
                assert_eq!(response.status(), StatusCode::OK, "{mode:?} GET {path}");
                assert!(
                    !response.headers().contains_key(header::CACHE_CONTROL),
                    "{mode:?} GET {path}"
                );
            }
            Ok(())
        })?;
    }
    Ok(())
}
