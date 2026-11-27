//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AssetRouteTest.kt`.
//!
//! Bundle assets precede content lookup so the shell can always load its own resources.
//! Live content assets still require read access, and their served media type controls sandboxing.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use http::{StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::{
    principal::Principal,
    root::ServerTopLevel,
    theming::{ThemeMode, ThemeStylesheets},
};
use plainbase_fs::close_file;
use plainbase_http::routes::{
    EmbeddedFrontend, FrontendBundle, asset_route, bundle_resource_bytes, decode_query_component,
    frontend_static_routes, theme_routes,
};
use plainbase_http::{
    RouteParts, RouteState, bundled_shell_html, install_shell_security_headers,
    shell_security_headers_plugin,
};
use plainbase_testkit::{with_temp_tree, write_page};
use regex::Regex;
use tower::ServiceExt;

use rest::{BoxError, RestHarness, TestRouteOptions, fixed_principal, rest_test};

#[path = "support/rest.rs"]
pub mod rest;

pub fn asset_test_router(parts: RouteParts) -> Router {
    let csp = install_shell_security_headers(&EmbeddedFrontend::embedded())
        .expect("the bundled shell has one inline script");
    Router::new()
        .fallback(bundle_request)
        .with_state(parts.seal())
        .layer(middleware::map_response(move |response| {
            let csp = csp.clone();
            async move {
                match csp {
                    Some(csp) => shell_security_headers_plugin(&csp, response),
                    None => response,
                }
            }
        }))
}

async fn bundle_request(State(state): State<RouteState>, request: Request) -> Response {
    let frontend = EmbeddedFrontend::embedded();
    let path = request.uri().path();
    let mount = path
        .split('/')
        .find(|segment| !segment.is_empty())
        .and_then(|segment| decode_query_component(segment, false).ok());
    match mount.as_deref() {
        Some(ServerTopLevel::ASSETS) => asset_route(state, frontend, request).await,
        Some(ServerTopLevel::PLAINBASE) => theme_routes(state, request).await,
        _ => match FrontendBundle::match_path(path) {
            Some(matched) => frontend_static_routes(state, frontend, matched, request).await,
            None => StatusCode::NOT_FOUND.into_response(),
        },
    }
}

/// Read the actual script and stylesheet targets before seeding their content shadows.
pub fn embedded_shell_bundle_refs() -> (String, String) {
    let html =
        bundled_shell_html(&EmbeddedFrontend::embedded()).expect("the fixture embeds the shell");
    let target = |pattern| {
        let regex = Regex::new(pattern).expect("the bundle reference pattern is valid");
        let (_, [reference]) = regex
            .captures(&html)
            .expect("the shell has a bundle reference")
            .extract();
        reference.to_owned()
    };
    (
        target(r#"src="(/assets/[^"]+\.js)""#),
        target(r#"href="(/assets/[^"]+\.css)""#),
    )
}

/// Read the embedded source used to compare a response with the public bundle.
pub fn embedded_bundle_bytes(reference: &str) -> &'static [u8] {
    let path = reference
        .strip_prefix('/')
        .expect("absolute bundle reference");
    bundle_resource_bytes(&EmbeddedFrontend::embedded(), path)
        .expect("the shell's bundle entry exists")
}

/// Keep the real facade gates and a seeded content tree while fixing the caller to anonymous.
pub fn enforced_anon_app<T>(
    auth_mode: AuthMode,
    proxy_secret: Option<String>,
    seed: impl FnOnce(&Path) -> Result<(), BoxError>,
    block: impl AsyncFnOnce(Router, &RestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_temp_tree(
        |root| {
            write_page(root, "doc.md", DOC_WITH_TITLE)?;
            seed(root)
        },
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions {
                    auth_mode,
                    proxy_secret,
                    enforced: true,
                    extract: Some(Box::new(fixed_principal(Principal::Anonymous))),
                    ..TestRouteOptions::default()
                },
                asset_test_router,
                block,
            )
        },
    )
}

async fn get(router: &Router, path: &str) -> Result<Response, BoxError> {
    Ok(router
        .clone()
        .oneshot(Request::get(path).body(Body::empty())?)
        .await?)
}

fn assert_content_type_without_parameters(response: &Response, expected: &str) {
    let actual = response.headers()[header::CONTENT_TYPE]
        .to_str()
        .expect("a text content type")
        .split(';')
        .next()
        .unwrap_or_default();
    // Ktor trims type and subtype separately, so `IMAGE / SVG+XML` is `image/svg+xml`.
    fn parts(media: &str) -> Option<(&str, &str)> {
        media
            .split_once('/')
            .map(|(kind, sub)| (kind.trim(), sub.trim()))
    }
    let matches = match (parts(actual), parts(expected)) {
        (Some((kind, sub)), Some((want_kind, want_sub))) => {
            kind.eq_ignore_ascii_case(want_kind) && sub.eq_ignore_ascii_case(want_sub)
        }
        _ => false,
    };
    assert!(matches, "expected media type {expected}, got {actual}");
}

fn write_asset(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(bytes);
    written.and(close_file(file))
}

const DOC_WITH_TITLE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/asset-route/doc-with-title.md"
));

#[test]
fn a_content_tree_asset_serves_with_its_mapped_content_type() -> Result<(), BoxError> {
    let demo_docs = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ));
    rest_test(
        demo_docs,
        |_| Ok(()),
        TestRouteOptions::default(),
        asset_test_router,
        async |router, _| {
            let response = get(&router, "/assets/docs/infra/assets/diagram.svg").await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_content_type_without_parameters(&response, "image/svg+xml");
            Ok(())
        },
    )
}

#[test]
fn a_lowercase_mmd_asset_returns_exact_source_bytes_as_an_octet_stream() -> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            write_page(
                root,
                "doc.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/asset-route/doc.md"
                )),
            )?;
            fs::create_dir(root.join("diagrams"))?;
            write_asset(
                &root.join("diagrams/flow.mmd"),
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/asset-route/flow.mmd"
                )),
            )?;
            Ok(())
        },
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                asset_test_router,
                async |router, _| {
                    let response = get(&router, "/assets/docs/diagrams/flow.mmd").await?;
                    assert_eq!(response.status(), StatusCode::OK);
                    assert_content_type_without_parameters(&response, "application/octet-stream");
                    assert_eq!(
                        response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                        "nosniff"
                    );
                    let body = to_bytes(response.into_body(), usize::MAX).await?;
                    assert_eq!(body.as_ref(), b"\xef\xbb\xbfgraph\r\n");
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn a_non_bundle_indexed_content_asset_whose_on_disk_file_vanished_is_404() -> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            write_page(root, "doc.md", DOC_WITH_TITLE)?;
            write_asset(&root.join("orphan.bin"), b"real bytes")?;
            Ok(())
        },
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                asset_test_router,
                async |router, _| {
                    let uri = "/assets/docs/orphan.bin";
                    assert_eq!(get(&router, uri).await?.status(), StatusCode::OK);
                    // Keep the published membership stale so only the live file read can miss.
                    fs::remove_file(root.join("orphan.bin"))?;
                    assert_eq!(get(&router, uri).await?.status(), StatusCode::NOT_FOUND);
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn enforced_anonymous_a_shadow_at_a_bundle_path_still_serves_the_public_bundle_bytes_never_the_planted_content()
-> Result<(), BoxError> {
    let (js, css) = embedded_shell_bundle_refs();
    let shadows = [(&js, "SHADOW-JS"), (&css, "SHADOW-CSS")];
    assert_eq!(shadows.len(), 2);
    enforced_anon_app(
        AuthMode::Builtin,
        None,
        |root| {
            for (reference, bytes) in shadows {
                let path = reference.strip_prefix("/assets/").expect("asset reference");
                write_asset(&root.join(path), bytes.as_bytes())?;
            }
            Ok(())
        },
        async |router, _| {
            for reference in [&js, &css] {
                let response = get(&router, reference).await?;
                assert_eq!(response.status(), StatusCode::OK, "{reference}");
                let body = to_bytes(response.into_body(), usize::MAX).await?;
                assert_eq!(
                    String::from_utf8_lossy(&body),
                    String::from_utf8_lossy(embedded_bundle_bytes(reference)),
                    "{reference}"
                );
            }
            Ok(())
        },
    )
}

#[test]
fn the_per_asset_sandbox_csp_is_keyed_to_the_served_content_type() -> Result<(), BoxError> {
    const SVG: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-route/diagram.svg"
    ));
    const PDF: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-route/paper.pdf"
    ));
    const HTML: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-route/evil.html"
    ));
    const SANDBOX: Option<&str> = Some("sandbox; script-src 'none'");
    let cases = [
        ("diagram.svg", SVG.as_bytes(), SANDBOX),
        ("paper.pdf", PDF.as_bytes(), SANDBOX),
        ("photo.png", b"\x89PNG", None),
        ("evil.html", HTML.as_bytes(), None),
    ];
    assert_eq!(cases.len(), 4);
    with_temp_tree(
        |root| {
            write_page(root, "doc.md", DOC_WITH_TITLE)?;
            for (name, bytes, _) in cases {
                write_asset(&root.join(name), bytes)?;
            }
            Ok(())
        },
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                asset_test_router,
                async |router, _| {
                    for (name, _, sandbox) in cases {
                        let response = get(&router, &format!("/assets/docs/{name}")).await?;
                        assert_eq!(response.status(), StatusCode::OK, "{name}");
                        let csp = response.headers().get(header::CONTENT_SECURITY_POLICY);
                        assert_eq!(
                            csp.map(|value| value.to_str()).transpose()?,
                            sandbox,
                            "{name}"
                        );
                        // A browser cannot interpret the octet-stream download as an HTML document.
                        if name == "evil.html" {
                            assert_content_type_without_parameters(
                                &response,
                                "application/octet-stream",
                            );
                            assert_eq!(
                                response.headers()[header::X_CONTENT_TYPE_OPTIONS],
                                "nosniff"
                            );
                        }
                    }
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn theme_500_headers_on_a_hop_panic() -> Result<(), BoxError> {
    #[derive(Debug, Default)]
    struct PanickingTheme(AtomicUsize);

    impl ThemeStylesheets for PanickingTheme {
        fn definition(&self, mode: ThemeMode) -> Vec<u8> {
            if mode == ThemeMode::Light {
                self.0.fetch_add(1, Ordering::Relaxed);
                panic!("injected theme failure");
            }
            Vec::new()
        }

        fn r#override(&self) -> Vec<u8> {
            Vec::new()
        }
    }

    let themes = Arc::new(PanickingTheme::default());
    with_temp_tree(
        |_| Ok(()),
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions {
                    auth_mode: AuthMode::Off,
                    themes: Some(themes.clone()),
                    ..TestRouteOptions::default()
                },
                asset_test_router,
                async |router, _| {
                    let response = get(&router, "/_plainbase/theme-light.css").await?;
                    let (parts, body) = response.into_parts();
                    let body = to_bytes(body, usize::MAX).await?;
                    assert_eq!(parts.status, StatusCode::INTERNAL_SERVER_ERROR);
                    for (name, expected) in [
                        (header::CACHE_CONTROL, "no-store"),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ] {
                        let mut values = parts.headers.get_all(name).iter();
                        assert_eq!(
                            values.next(),
                            Some(&header::HeaderValue::from_static(expected))
                        );
                        assert_eq!(values.next(), None);
                    }
                    assert_eq!(parts.headers[header::CONTENT_TYPE], "application/json");
                    assert_eq!(
                        body.as_ref(),
                        br#"{"error":{"code":"internal_error","message":"Internal server error"}}"#
                    );
                    Ok(())
                },
            )
        },
    )?;
    assert_eq!(themes.0.load(Ordering::Relaxed), 1);
    Ok(())
}
