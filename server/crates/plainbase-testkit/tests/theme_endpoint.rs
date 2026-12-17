//! Theme stylesheet responses, exact CSS bytes, and request method handling.

use std::fs::{self, File};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::{Router, response::Response};
use http::{Method, StatusCode, header};
use indexmap::IndexMap;
use plainbase_config::AuthMode;
use plainbase_domain::theming::{
    BundledThemeStylesheets, SHIPPED_PAIRS, ThemeLeaf, ThemeMode, ThemeName, ThemeSelection,
    ThemeStylesheets, TintedConversion, TintedSchemes,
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

const NAMED_LIGHT: &[u8] =
    b":where(:root:not([data-theme=\"dark\"])) { --pb-theme-background: #fbfaf7; }\n";
const NAMED_DARK: &[u8] =
    b":where(:root[data-theme=\"dark\"]) { --pb-theme-background: #15171a; }\n";

fn tinted_scheme() -> String {
    let mut scheme =
        "system: \"base16\"\nname: \"Ink\"\nauthor: \"Plainbase\"\npalette:\n".to_owned();
    for slot in "0123456789ABCDEF".chars() {
        scheme.push_str(&format!("  base0{slot}: \"#1a2b3c\"\n"));
    }
    scheme
}

/// The fixed endpoints' fixture plus three named pairs: `ink` has both sides, `tinted` only a dark
/// scheme, and `broken` a light file that is not UTF-8.
fn named_theme_test(
    mode: AuthMode,
    block: impl AsyncFnOnce(Router, ThemeEndpointBytes) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let data = tempfile::Builder::new()
        .prefix("pb-theme-named")
        .tempdir()?;
    let paper = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-endpoint/paper.css"
    ));
    let custom = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/theme-endpoint/custom.css"
    ));
    let scheme = tinted_scheme();
    for (name, bytes) in [
        ("paper.css", paper.as_bytes()),
        ("custom.css", custom.as_bytes()),
        ("ink-light.css", NAMED_LIGHT),
        ("ink-dark.css", NAMED_DARK),
        ("tinted.yaml", scheme.as_bytes()),
        ("broken.css", &[0xff]),
    ] {
        let mut file = File::create(data.path().join(name))?;
        let written = file.write_all(bytes);
        written.and(close_file(file))?;
    }
    let pair = |light: Option<&str>, dark: Option<&str>| ThemeSelection {
        light: light.and_then(ThemeLeaf::of),
        dark: dark.and_then(ThemeLeaf::of),
    };
    let name = |raw| ThemeName::of(raw).ok_or("invalid theme fixture name");
    let themes = LocalThemeStylesheets::new(
        data.path().to_owned(),
        pair(Some("paper.css"), None),
        embedded_theme_builtins(&EmbeddedFrontend::embedded())?,
    )
    .with_named(
        vec![
            (
                name("ink")?,
                pair(Some("ink-light.css"), Some("ink-dark.css")),
            ),
            (name("tinted")?, pair(None, Some("tinted.yaml"))),
            (name("broken")?, pair(Some("broken.css"), None)),
        ],
        Vec::new(),
    );
    let outcome = theme_endpoint_test(mode, false, Some(Arc::new(themes)), block);
    data.close()?;
    outcome
}

async fn send(client: &Router, method: Method, path: &str) -> Result<(Response, Bytes), BoxError> {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())?;
    let mut response = client.clone().oneshot(request).await?;
    let bytes = to_bytes(std::mem::take(response.body_mut()), usize::MAX).await?;
    Ok((response, bytes))
}

#[test]
fn mode_get_named_path_serves_its_exact_css() -> Result<(), BoxError> {
    for mode in AUTH_MODES {
        named_theme_test(mode, async |client, _| {
            for (path, expected) in [
                ("/_plainbase/theme-ink-light.css", NAMED_LIGHT),
                ("/_plainbase/theme-ink-dark.css", NAMED_DARK),
            ] {
                let (response, bytes) = send(&client, Method::GET, path).await?;
                assert_theme_css(&response, &bytes, expected);
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn off_get_named_path_in_a_served_encoding_serves_its_exact_css() -> Result<(), BoxError> {
    named_theme_test(AuthMode::Off, async |client, _| {
        for path in [
            "/%5Fplainbase/theme-ink-light.css",
            "/_plainbase/theme-ink-light%2Ecss",
        ] {
            let (response, bytes) = send(&client, Method::GET, path).await?;
            assert_theme_css(&response, &bytes, NAMED_LIGHT);
        }
        Ok(())
    })
}

#[test]
fn mode_method_named_path_allows_only_get_with_an_empty_405() -> Result<(), BoxError> {
    for mode in AUTH_MODES {
        named_theme_test(mode, async |client, fixture| {
            let needles: Vec<&[u8]> = fixture
                .needles
                .into_iter()
                .chain([NAMED_LIGHT, NAMED_DARK])
                .collect();
            for method in OTHER_METHODS.into_iter().chain([Method::HEAD]) {
                for path in [
                    "/_plainbase/theme-ink-light.css",
                    "/_plainbase/theme-ink-dark.css",
                ] {
                    let (response, bytes) = send(&client, method.clone(), path).await?;
                    assert_theme_method_not_allowed(&response, &bytes, &needles);
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn off_get_named_scheme_path_serves_its_converted_css() -> Result<(), BoxError> {
    let TintedConversion::Definition { css } =
        TintedSchemes::convert(&tinted_scheme(), ThemeMode::Dark)
    else {
        panic!("the inline scheme converts");
    };
    named_theme_test(AuthMode::Off, async |client, _| {
        let (response, bytes) =
            send(&client, Method::GET, "/_plainbase/theme-tinted-dark.css").await?;
        assert_theme_css(&response, &bytes, css.as_bytes());
        Ok(())
    })
}

#[test]
fn off_get_one_sided_named_path_serves_the_bundled_definition_for_its_missing_side()
-> Result<(), BoxError> {
    named_theme_test(AuthMode::Off, async |client, fixture| {
        let [bundled_light, ..] = fixture.needles;
        let (response, bytes) =
            send(&client, Method::GET, "/_plainbase/theme-tinted-light.css").await?;
        assert_theme_css(&response, &bytes, bundled_light);
        Ok(())
    })
}

#[test]
fn off_get_unreadable_named_file_serves_the_bundled_definition() -> Result<(), BoxError> {
    named_theme_test(AuthMode::Off, async |client, fixture| {
        let [bundled_light, ..] = fixture.needles;
        let (response, bytes) =
            send(&client, Method::GET, "/_plainbase/theme-broken-light.css").await?;
        assert_theme_css(&response, &bytes, bundled_light);
        Ok(())
    })
}

#[test]
fn off_shipped_path_serves_its_exact_css_and_allows_only_get() -> Result<(), BoxError> {
    named_theme_test(AuthMode::Off, async |client, fixture| {
        // The fixture's `[theme]` selects paper.css for light, which `plainbase` must not follow.
        let [bundled_light, bundled_dark, ..] = fixture.needles;
        let shipped = SHIPPED_PAIRS
            .iter()
            .map(|pair| (pair.name, pair.light.as_bytes(), pair.dark.as_bytes()));
        for (name, light, dark) in [("plainbase", bundled_light, bundled_dark)]
            .into_iter()
            .chain(shipped)
        {
            let needles: Vec<&[u8]> = fixture.needles.into_iter().chain([light, dark]).collect();
            for (side, css) in [("light", light), ("dark", dark)] {
                let path = format!("/_plainbase/theme-{name}-{side}.css");
                let (response, bytes) = send(&client, Method::GET, &path).await?;
                assert_theme_css(&response, &bytes, css);
                for method in OTHER_METHODS.into_iter().chain([Method::HEAD]) {
                    let (response, bytes) = send(&client, method, &path).await?;
                    assert_theme_method_not_allowed(&response, &bytes, &needles);
                }
            }
        }
        Ok(())
    })
}

#[test]
fn mode_unconfigured_named_path_answers_as_an_unknown_namespace_path() -> Result<(), BoxError> {
    for mode in AUTH_MODES {
        named_theme_test(mode, async |client, _| {
            for method in [Method::GET, Method::POST] {
                let (named, named_bytes) =
                    send(&client, method.clone(), "/_plainbase/theme-other-light.css").await?;
                let (unknown, unknown_bytes) =
                    send(&client, method, "/_plainbase/nope.css").await?;
                assert_eq!(named.status(), StatusCode::NOT_FOUND);
                assert_eq!(named.status(), unknown.status());
                assert_eq!(named.headers(), unknown.headers());
                assert_eq!(named_bytes, unknown_bytes);
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn off_method_named_path_with_a_trailing_slash_or_uppercase_is_an_unknown_namespace_path()
-> Result<(), BoxError> {
    named_theme_test(AuthMode::Off, async |client, _| {
        let methods = [Method::GET, Method::HEAD].into_iter().chain(OTHER_METHODS);
        for method in methods {
            for path in [
                "/_plainbase/theme-ink-light.css/",
                "/_plainbase/THEME-INK-LIGHT.css",
                "/_plainbase/theme-Ink-light.css",
            ] {
                let (named, named_bytes) = send(&client, method.clone(), path).await?;
                let (unknown, unknown_bytes) =
                    send(&client, method.clone(), "/_plainbase/nope.css").await?;
                assert_eq!(named.status(), StatusCode::NOT_FOUND);
                assert_eq!(named.headers(), unknown.headers());
                assert_eq!(named_bytes, unknown_bytes);
            }
        }
        Ok(())
    })
}

#[test]
fn off_get_fixed_path_with_named_pairs_configured_serves_unchanged_bytes() -> Result<(), BoxError> {
    named_theme_test(AuthMode::Off, async |client, fixture| {
        for path in theme_endpoint_paths() {
            let (response, bytes) = send(&client, Method::GET, path).await?;
            assert_theme_css(&response, &bytes, fixture.expected[path]);
        }
        Ok(())
    })
}
