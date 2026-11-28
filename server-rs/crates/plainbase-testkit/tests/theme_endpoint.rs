//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ThemeEndpointTest.kt`.

use std::fs::{self, File};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::{Router, response::Response};
use http::{Method, StatusCode, header};
use indexmap::IndexMap;
use plainbase_config::AuthMode;
use plainbase_domain::theming::{
    BundledThemeStylesheets, ThemeLeaf, ThemeMode, ThemeSelection, ThemeStylesheets,
};
use plainbase_fs::{LocalThemeStylesheets, close_file};
use plainbase_http::routes::{
    EmbeddedFrontend, MissingEmbeddedThemeStylesheet, X_CONTENT_TYPE_OPTIONS,
    bundle_resource_bytes, embedded_theme_builtins, take_media_range,
};
use plainbase_testkit::IndexHarness;
use tower::ServiceExt;

#[path = "browser_support/noop_search.rs"]
mod noop_search;
pub mod support;

use noop_search::noop_search_provider;
use support::rest::{BoxError, TestRouteOptions, rest_test, test_route_context};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

pub const AUTH_MODES: [AuthMode; 3] = [AuthMode::Off, AuthMode::Builtin, AuthMode::Proxy];
pub const OTHER_METHODS: [Method; 5] = [
    Method::POST,
    Method::PUT,
    Method::DELETE,
    Method::PATCH,
    Method::OPTIONS,
];

pub fn theme_endpoint_paths() -> [&'static str; 3] {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-endpoint/paths.txt"
    ))
    .lines()
    .collect::<Vec<_>>()
    .try_into()
    .expect("three public theme endpoint paths")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeEndpointBytes {
    pub expected: IndexMap<&'static str, &'static [u8]>,
    pub needles: [&'static [u8]; 4],
}

pub fn theme_endpoint_test(
    mode: AuthMode,
    bundled: bool,
    themes: Option<Arc<dyn ThemeStylesheets>>,
    block: impl AsyncFnOnce(Router, ThemeEndpointBytes) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let temporary = tempfile::Builder::new()
        .prefix("pb-theme-endpoint")
        .tempdir()?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let content = temporary.path().join("content");
        let data = temporary.path().join("data");
        fs::create_dir(&content)?;
        fs::create_dir(&data)?;
        let paper = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/theme-endpoint/paper.css"
        ))
        .as_bytes();
        let custom = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/theme-endpoint/custom.css"
        ))
        .as_bytes();
        for (name, bytes) in [("paper.css", paper), ("custom.css", custom)] {
            let mut file = File::create(data.join(name))?;
            let written = file.write_all(bytes);
            written.and(close_file(file))?;
        }

        let frontend = EmbeddedFrontend::embedded();
        let resource = |path| {
            bundle_resource_bytes(&frontend, path).ok_or(MissingEmbeddedThemeStylesheet { path })
        };
        let light = resource("_plainbase/plainbase-theme-light.css")?;
        let dark = resource("_plainbase/plainbase-theme-dark.css")?;
        let [light_path, dark_path, custom_path] = theme_endpoint_paths();
        let bytes = ThemeEndpointBytes {
            expected: IndexMap::from([
                (light_path, if bundled { light } else { paper }),
                (dark_path, dark),
                (custom_path, if bundled { &[] } else { custom }),
            ]),
            needles: [light, dark, paper, custom],
        };
        let port: Arc<dyn ThemeStylesheets> = match themes {
            Some(port) => port,
            None if bundled => Arc::new(BundledThemeStylesheets::new(embedded_theme_builtins(
                &frontend,
            )?)),
            None => Arc::new(LocalThemeStylesheets::new(
                data,
                ThemeSelection {
                    light: Some(
                        ThemeLeaf::of("paper.css").ok_or("invalid theme fixture leaf paper.css")?,
                    ),
                    dark: None,
                },
                embedded_theme_builtins(&frontend)?,
            )),
        };
        let options = TestRouteOptions {
            auth_mode: mode,
            enforced: mode != AuthMode::Off,
            proxy_secret: (mode == AuthMode::Proxy).then(|| "theme-endpoint-secret".to_owned()),
            themes: Some(port),
            ..TestRouteOptions::default()
        };
        if mode == AuthMode::Off {
            return rest_test(
                &content,
                |_| Ok(()),
                options,
                rest_module_client,
                async |client, _| block(client, bytes).await,
            );
        }

        let harness = IndexHarness::new(&content)?;
        let request = catch_unwind(AssertUnwindSafe(|| {
            harness.builder.rebuild()?;
            let parts = test_route_context(&harness, noop_search_provider(), options)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(block(rest_module_client(parts)?, bytes))
        }));
        // Drop the request runtime before closing the index and removing the theme files.
        finish_rest_fixture(request, [harness.close()])
    }));
    // The outer cleanup takes precedence if removal fails after a request failure.
    temporary.close()?;
    outcome.unwrap_or_else(|panic| resume_unwind(panic))
}

fn header_values(response: &Response, name: header::HeaderName) -> Vec<&header::HeaderValue> {
    response.headers().get_all(name).iter().collect()
}

pub fn assert_theme_css(response: &Response, bytes: &[u8], expected: &[u8]) {
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        header_values(response, header::CONTENT_TYPE),
        ["text/css; charset=UTF-8"]
    );
    assert_eq!(header_values(response, header::CACHE_CONTROL), ["no-store"]);
    assert_eq!(header_values(response, X_CONTENT_TYPE_OPTIONS), ["nosniff"]);
    assert!(!response.headers().contains_key(header::ETAG));
    assert!(!response.headers().contains_key(header::LAST_MODIFIED));
    assert_eq!(bytes, expected);
}

pub fn assert_theme_method_not_allowed(response: &Response, bytes: &[u8], needles: &[&[u8]]) {
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        header_values(response, header::CONTENT_TYPE),
        ["text/plain; charset=UTF-8"]
    );
    assert_eq!(header_values(response, header::ALLOW), ["GET"]);
    assert_eq!(header_values(response, header::CACHE_CONTROL), ["no-store"]);
    assert_eq!(header_values(response, X_CONTENT_TYPE_OPTIONS), ["nosniff"]);
    assert_eq!(header_values(response, header::CONTENT_LENGTH), ["0"]);
    assert!(bytes.is_empty());

    let served_as_css = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|mut field| take_media_range(&mut field, |_, _| {}).split_once('/'))
        .is_some_and(|(kind, subtype)| {
            kind.trim_ascii().eq_ignore_ascii_case("text")
                && subtype.trim_ascii().eq_ignore_ascii_case("css")
        });
    assert!(!served_as_css, "not served as CSS");
    assert!(
        !needles.iter().any(|needle| needle.is_empty()
            || bytes.windows(needle.len()).any(|window| window == *needle)),
        "no fallback or sentinel byte run",
    );
}

#[test]
fn mode_get_path_serves_exact_css() -> Result<(), BoxError> {
    let paths = theme_endpoint_paths();
    assert_eq!(AUTH_MODES.len() * paths.len(), 9);
    for mode in AUTH_MODES {
        for path in paths {
            theme_endpoint_test(mode, false, None, async |client, fixture| {
                let request = Request::get(path).body(Body::empty())?;
                let mut response = client.oneshot(request).await?;
                let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
                assert_theme_css(&response, &bytes, fixture.expected[path]);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn mode_get_path_with_a_query_serves_the_same_exact_css() -> Result<(), BoxError> {
    let paths = theme_endpoint_paths();
    assert_eq!(AUTH_MODES.len() * paths.len(), 9);
    for mode in AUTH_MODES {
        for path in paths {
            theme_endpoint_test(mode, false, None, async |client, fixture| {
                let request = Request::get(format!("{path}?v=1")).body(Body::empty())?;
                let mut response = client.oneshot(request).await?;
                let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
                assert_theme_css(&response, &bytes, fixture.expected[path]);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn mode_method_path_allows_only_get_with_an_empty_405() -> Result<(), BoxError> {
    let paths = theme_endpoint_paths();
    let cases: Vec<_> = AUTH_MODES
        .into_iter()
        .flat_map(|mode| {
            paths.into_iter().flat_map(move |path| {
                OTHER_METHODS
                    .into_iter()
                    .map(move |method| (mode, path, method))
            })
        })
        .collect();
    assert_eq!(cases.len(), 45);
    for (mode, path, method) in cases {
        theme_endpoint_test(mode, false, None, async |client, fixture| {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())?;
            let mut response = client.oneshot(request).await?;
            let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
            assert_theme_method_not_allowed(&response, &bytes, &fixture.needles);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn mode_head_path_allows_only_get_with_an_empty_405() -> Result<(), BoxError> {
    let paths = theme_endpoint_paths();
    assert_eq!(AUTH_MODES.len() * paths.len(), 9);
    for mode in AUTH_MODES {
        for path in paths {
            theme_endpoint_test(mode, false, None, async |client, fixture| {
                let request = Request::head(path).body(Body::empty())?;
                let mut response = client.oneshot(request).await?;
                let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
                assert_theme_method_not_allowed(&response, &bytes, &fixture.needles);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn off_bundled_get_path_serves_its_complete_definition_or_empty_override() -> Result<(), BoxError> {
    for path in theme_endpoint_paths() {
        theme_endpoint_test(AuthMode::Off, true, None, async |client, fixture| {
            let request = Request::get(path).body(Body::empty())?;
            let mut response = client.oneshot(request).await?;
            let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
            assert_theme_css(&response, &bytes, fixture.expected[path]);
            Ok(())
        })?;
    }
    Ok(())
}

#[derive(Debug, Default)]
struct ThrowingThemeStylesheets {
    light_calls: AtomicUsize,
}

impl ThemeStylesheets for ThrowingThemeStylesheets {
    fn definition(&self, mode: ThemeMode) -> Vec<u8> {
        match mode {
            ThemeMode::Light => {
                self.light_calls.fetch_add(1, Ordering::Relaxed);
                // The port cannot return an error. Inject an unwind to exercise the route's failure handling.
                panic!("injected theme failure");
            }
            ThemeMode::Dark => panic!("unexpected dark theme definition call"),
        }
    }

    fn r#override(&self) -> Vec<u8> {
        panic!("unexpected theme override call");
    }
}

#[test]
fn off_get_a_throwing_theme_port_keeps_both_response_headers_on_the_500() -> Result<(), BoxError> {
    let themes = Arc::new(ThrowingThemeStylesheets::default());
    theme_endpoint_test(
        AuthMode::Off,
        false,
        Some(themes.clone()),
        async |client, _| {
            let request = Request::get(theme_endpoint_paths()[0]).body(Body::empty())?;
            let mut response = client.oneshot(request).await?;
            to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(
                header_values(&response, header::CACHE_CONTROL),
                ["no-store"]
            );
            assert_eq!(
                header_values(&response, X_CONTENT_TYPE_OPTIONS),
                ["nosniff"]
            );
            Ok(())
        },
    )?;
    assert_eq!(themes.light_calls.load(Ordering::Relaxed), 1);
    Ok(())
}
