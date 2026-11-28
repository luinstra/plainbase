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
use axum::extract::Request;
use axum::response::Response;
use http::{StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::{
    kt,
    principal::Principal,
    theming::{ThemeMode, ThemeStylesheets},
};
use plainbase_fs::close_file;
use plainbase_http::bundled_shell_html;
use plainbase_http::routes::{EmbeddedFrontend, bundle_resource_bytes};
use plainbase_testkit::{with_temp_tree, write_page};
use regex::Regex;
use serde_json::Value;
use tower::ServiceExt;

use support::rest::{BoxError, RestHarness, TestRouteOptions, fixed_principal, rest_test};

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::primitive_content;
use support::rest_module::rest_module_client;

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
                rest_module_client,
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

/// Read the hashed script target from the served shell so the fixture follows the actual bundle.
pub async fn resolve_bundle_ref(client: &Router) -> Result<String, BoxError> {
    let html = response_text(get(client, "/docs/anything").await?).await?;
    Ok(bundle_reference(&html, r#"src="(/assets/[^"]+)""#)?.to_owned())
}

async fn response_text(response: Response) -> Result<String, BoxError> {
    if response.headers().contains_key(header::CONTENT_TYPE) {
        read_assertions::body_as_text(response).await
    } else {
        Ok(kt::decode_to_string(
            &to_bytes(response.into_body(), usize::MAX).await?,
        ))
    }
}

fn bundle_reference<'a>(html: &'a str, pattern: &str) -> Result<&'a str, BoxError> {
    let regex = Regex::new(pattern)?;
    regex
        .captures(html)
        .and_then(|matches| matches.get(1))
        .map(|target| target.as_str())
        .ok_or_else(|| format!("the served shell has no bundle reference for {pattern}").into())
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

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

#[test]
fn a_content_tree_asset_serves_with_its_mapped_content_type() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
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
                rest_module_client,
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
fn traversal_and_malformed_encoding_are_rejected_md_files_are_not_assets() -> Result<(), BoxError> {
    async fn error_code(response: Response) -> Result<String, BoxError> {
        let body: Value = serde_json::from_str(&response_text(response).await?)?;
        let code = body.pointer("/error/code").ok_or("missing error code")?;
        Ok(primitive_content(code).into_owned())
    }

    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |router, _| {
            // Rootless traversal is rejected on the full tail before any root decision.
            let literal = get(&router, "/assets/../secrets").await?;
            assert_eq!(literal.status(), StatusCode::BAD_REQUEST);
            assert_eq!(error_code(literal).await?, "invalid_path");

            let encoded = get(&router, "/assets/%2e%2e/secrets").await?;
            assert_eq!(encoded.status(), StatusCode::BAD_REQUEST);
            assert_eq!(error_code(encoded).await?, "invalid_path");

            // One decode leaves a literal %2e%2e path component and the lookup misses.
            let over_encoded = get(&router, "/assets/docs/%252e%252e/secrets").await?;
            assert_eq!(over_encoded.status(), StatusCode::NOT_FOUND);

            // A Markdown page lives outside the asset namespace.
            let markdown = get(&router, "/assets/docs/guides/deploy-guide.md").await?;
            assert_eq!(markdown.status(), StatusCode::NOT_FOUND);
            assert_eq!(error_code(markdown).await?, "not_found");

            let absent = get(&router, "/assets/docs/no/such/file.png").await?;
            assert_eq!(absent.status(), StatusCode::NOT_FOUND);
            Ok(())
        },
    )
}

#[test]
fn the_spas_own_bundle_files_fall_back_to_the_embedded_static_assets() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |router, _| {
            let reference = resolve_bundle_ref(&router).await?;
            assert_eq!(get(&router, &reference).await?.status(), StatusCode::OK);
            Ok(())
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
                rest_module_client,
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
fn a_content_asset_at_a_bundle_path_is_shadowed_by_the_bundle_bundle_wins_integrity_across_the_js_and_css_slots()
-> Result<(), BoxError> {
    const SHADOW_JS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-route/shadow.js"
    ));
    const SHADOW_CSS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-route/shadow.css"
    ));
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", DOC_WITH_TITLE)?),
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                rest_module_client,
                async |router, harness| {
                    let shell = response_text(get(&router, "/docs/anything").await?).await?;
                    let js_ref = bundle_reference(&shell, r#"src="(/assets/[^"]+\.js)""#)?;
                    let css_ref = bundle_reference(&shell, r#"href="(/assets/[^"]+\.css)""#)?;
                    let js_text = response_text(get(&router, js_ref).await?).await?;
                    let css_text = response_text(get(&router, css_ref).await?).await?;

                    // A writer can plant a collision in either resource slot the shell trusts.
                    let js_path = root.join(js_ref.strip_prefix("/assets/").unwrap_or(js_ref));
                    let css_path = root.join(css_ref.strip_prefix("/assets/").unwrap_or(css_ref));
                    write_asset(&js_path, SHADOW_JS.as_bytes())?;
                    write_asset(&css_path, SHADOW_CSS.as_bytes())?;
                    harness.index.builder.rebuild()?;

                    let js = get(&router, js_ref).await?;
                    assert_eq!(js.status(), StatusCode::OK);
                    let served_js = response_text(js).await?;
                    assert_eq!(served_js, js_text);
                    assert_ne!(served_js, "SHADOW-JS");
                    let css = get(&router, css_ref).await?;
                    assert_eq!(css.status(), StatusCode::OK);
                    assert_eq!(response_text(css).await?, css_text);

                    // Keep the stale index entry so a content lookup would find a missing file.
                    fs::remove_file(js_path)?;
                    let vanished = get(&router, js_ref).await?;
                    assert_eq!(vanished.status(), StatusCode::OK);
                    assert_eq!(response_text(vanished).await?, js_text);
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
                rest_module_client,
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

// The login shell needs its own bundle before the anonymous client has credentials.
#[test]
fn enforced_builtin_anonymous_get_assets_bundle_js_200_the_shell_login_page_load()
-> Result<(), BoxError> {
    enforced_anon_app(
        AuthMode::Builtin,
        None,
        |_| Ok(()),
        async |router, _| {
            let bundle = resolve_bundle_ref(&router).await?;
            assert_eq!(get(&router, &bundle).await?.status(), StatusCode::OK);
            Ok(())
        },
    )
}

#[test]
fn enforced_proxy_anonymous_get_assets_bundle_js_200() -> Result<(), BoxError> {
    enforced_anon_app(
        AuthMode::Proxy,
        Some("s".into()),
        |_| Ok(()),
        async |router, _| {
            let bundle = resolve_bundle_ref(&router).await?;
            assert_eq!(get(&router, &bundle).await?.status(), StatusCode::OK);
            Ok(())
        },
    )
}

#[test]
fn enforced_anonymous_get_assets_non_colliding_content_asset_401_not_404_no_existence_leak()
-> Result<(), BoxError> {
    const ORPHAN: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-route/orphan-asset.bin"
    ));
    enforced_anon_app(
        AuthMode::Builtin,
        None,
        |root| {
            Ok(write_asset(
                &root.join("orphan-asset.bin"),
                ORPHAN.as_bytes(),
            )?)
        },
        async |router, _| {
            let bundle = resolve_bundle_ref(&router).await?;
            assert_ne!(bundle, "/assets/orphan-asset.bin");
            let response = get(&router, "/assets/docs/orphan-asset.bin").await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            Ok(())
        },
    )
}

#[test]
fn enforced_anonymous_get_assets_absent_non_bundle_401_same_as_a_content_asset_the_oracle_is_closed()
-> Result<(), BoxError> {
    // Matching the refusal for a present asset keeps membership private.
    enforced_anon_app(
        AuthMode::Builtin,
        None,
        |_| Ok(()),
        async |router, _| {
            let response = get(&router, "/assets/docs/no/such/file.png").await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            Ok(())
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
                rest_module_client,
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
