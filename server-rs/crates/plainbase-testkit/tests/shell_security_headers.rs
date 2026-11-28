//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ShellSecurityHeadersTest.kt`.
//!
//! The shell header layer gates on the HTML media type, covering prefix-collision documents and
//! leaving conditional asset responses alone. Its script directive pins the bundled inline bytes,
//! and extraction fails closed unless there is exactly one executable inline script.

use std::{path::Path, sync::LazyLock};

use axum::{Router, body::Body, response::Response};
use http::{HeaderName, HeaderValue, Request, StatusCode, header};
use plainbase_http::routes::{CONTENT_SECURITY_POLICY, EmbeddedFrontend, X_CONTENT_TYPE_OPTIONS};
use plainbase_http::{build_shell_csp, bundled_shell_html, inline_script_hash};
use regex::Regex;
use tower::ServiceExt;

#[path = "rest_routing/client.rs"]
pub mod browser_client;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use browser_client::{body_as_text, get, get_following_redirects, get_following_redirects_with};
use support::rest::{BoxError, TestRouteOptions, rest_test};
use support::rest_module::rest_module_client;

const DEMO_DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/demo-docs");
const LOCAL_REPRESENTATION: HeaderName =
    HeaderName::from_static("x-plainbase-local-representation");

pub static EXPECTED_HASH: LazyLock<String> = LazyLock::new(|| {
    let shell = bundled_shell_html(&EmbeddedFrontend::embedded()).expect("embedded index.html");
    inline_script_hash(&shell).expect("the shell has exactly one executable inline script")
});

// Kotlin's case-insensitive pattern folds dotted and dotless i. Its whitespace is ASCII.
pub static STYLESHEET_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)<l[iİı]nk(?-u:\b)[^>]*[\x09-\x0D ]rel[\x09-\x0D ]*=[\x09-\x0D ]*["']stylesheet["'][^>]*>"#,
    )
    .expect("valid stylesheet link pattern")
});

pub fn assert_full_shell_csp(csp: Option<&str>) {
    let csp = csp.expect("shell Content-Security-Policy");
    let script_src = format!("script-src 'self' '{}'", *EXPECTED_HASH);
    for directive in [
        "default-src 'self'",
        &script_src,
        "style-src 'self' 'unsafe-inline'",
        "img-src 'self' data: https:",
        "font-src 'self'",
        "connect-src 'self'",
        "object-src 'none'",
        "base-uri 'self'",
        "frame-ancestors 'self'",
    ] {
        assert!(csp.contains(directive), "missing {directive:?} in {csp:?}");
    }
}

#[test]
fn should_match_the_shared_server_resource_template_to_the_actual_product_document_csp_builder() {
    let template = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../protocol/product-csp.txt"
    ));
    assert_eq!(
        template.strip_suffix('\n').expect("template ends in LF"),
        build_shell_csp("__SCRIPT_HASH__")
    );
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn the_inline_bootstrap_ends_before_the_first_stylesheet_in_the_bundled_shell()
-> Result<(), BoxError> {
    let shell = bundled_shell_html(&EmbeddedFrontend::embedded()).expect("embedded index.html");
    let opening_tag = Regex::new(r"(?i)<scr[iİı]pt(?-u:\b)[^>]*>")?;
    let closing_tag = Regex::new(r"(?i)</scr[iİı]pt>")?;
    let src_attribute = Regex::new(r"(?i)[\x09-\x0D ]src[\x09-\x0D ]*=")?;

    // An external opener is skipped like a failed lookahead. An inline match consumes its body
    // through the first closing tag, so a script-like string inside that body is not counted.
    let mut offset = 0;
    let mut inline_scripts = Vec::new();
    while let Some(opening) = opening_tag.find_at(&shell, offset) {
        if src_attribute.is_match(opening.as_str()) {
            offset = opening.start() + 1;
            continue;
        }
        let Some(closing) = closing_tag.find_at(&shell, opening.end()) else {
            break;
        };
        inline_scripts.push(closing.end());
        offset = closing.end();
    }
    assert_eq!(inline_scripts.len(), 1);
    let first_stylesheet = STYLESHEET_TAG.find(&shell).expect("first stylesheet link");
    assert!(inline_scripts[0] <= first_stylesheet.start());
    Ok(())
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn the_bundled_shell_links_the_app_stylesheet_then_generic_the_selected_definitions_and_the_custom_override()
-> Result<(), BoxError> {
    let shell = bundled_shell_html(&EmbeddedFrontend::embedded()).expect("embedded index.html");
    let href_attribute =
        Regex::new(r#"(?i)[\x09-\x0D ]href[\x09-\x0D ]*=[\x09-\x0D ]*["']([^"']+)["']"#)?;
    let hrefs: Vec<_> = STYLESHEET_TAG
        .find_iter(&shell)
        .map(|link| {
            let (_, [href]) = href_attribute
                .captures(link.as_str())
                .expect("stylesheet href")
                .extract();
            href
        })
        .collect();
    let app_stylesheet = Regex::new(r"\A/assets/[^/]+\.css\z")?;
    let app_sheets: Vec<_> = hrefs
        .iter()
        .copied()
        .filter(|href| app_stylesheet.is_match(href))
        .collect();
    assert_eq!(app_sheets.len(), 1);
    assert_eq!(
        hrefs,
        [
            app_sheets[0],
            "/plainbase-theme-generic.css",
            "/_plainbase/theme-light.css",
            "/_plainbase/theme-dark.css",
            "/_plainbase/custom.css",
        ]
    );
    Ok(())
}

#[test]
fn the_shell_csp_is_stamped_on_both_shell_serving_paths_with_the_full_directive_set_companion_headers()
-> Result<(), BoxError> {
    // The bare landing and the fallback tail each serve HTML. Following the redirect from /
    // would hit the landing a second time.
    let paths: Vec<_> = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/shell-security-headers/shell-paths.txt"
    ))
    .lines()
    .collect();
    assert_eq!(paths.len(), 2);
    shell_test(async |client| {
        for path in paths {
            let response = get_following_redirects(&client, path).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_full_shell_csp(shell_csp(&response)?);
            assert_companion_headers(&response);
            // The CSP frame-ancestors directive governs framing by itself.
            assert!(!response.headers().contains_key(header::X_FRAME_OPTIONS));
            assert!(!response.headers().contains_key(LOCAL_REPRESENTATION));
        }
        Ok(())
    })
}

#[test]
fn ordinary_tcp_cannot_select_private_shell_representation_by_spoofing_its_marker()
-> Result<(), BoxError> {
    shell_test(async |client| {
        let response = get_with_header(
            &client,
            "/docs",
            LOCAL_REPRESENTATION,
            HeaderValue::from_static("spa-shell-v1"),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key(LOCAL_REPRESENTATION));
        Ok(())
    })
}

#[test]
fn the_404_with_shell_body_answer_carries_the_same_headers_as_the_200_shell() -> Result<(), BoxError>
{
    shell_test(async |client| {
        // The browser renders this missing root as a document. Check the first response so a
        // redirect to some other HTML error cannot satisfy the shell policy check.
        let response = get(&client, "/nope/guides/deploy-guide").await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_full_shell_csp(shell_csp(&response)?);
        assert_companion_headers(&response);
        Ok(())
    })
}

#[test]
fn the_script_src_hash_equals_a_fresh_sha256_of_the_served_shells_inline_block_not_a_constant()
-> Result<(), BoxError> {
    shell_test(async |client| {
        let response = get_following_redirects(&client, "/docs/anything").await?;
        let csp = shell_csp(&response)?.expect("shell Content-Security-Policy");
        assert!(EXPECTED_HASH.starts_with("sha256-"));
        assert!(csp.contains(&format!("'{}'", *EXPECTED_HASH)));
        Ok(())
    })
}

#[test]
fn b4_the_text_html_gate_covers_prefix_collision_shell_paths_and_skips_api_asset_responses()
-> Result<(), BoxError> {
    shell_test(async |client| {
        // These look like mount prefixes to a string-prefix check but route to HTML documents.
        assert_full_shell_csp(shell_csp(
            &get_following_redirects(&client, "/apiary").await?,
        )?);
        assert_full_shell_csp(shell_csp(
            &get_following_redirects(&client, "/assetsx").await?,
        )?);

        let api_miss = get_following_redirects(&client, "/api/v1/nope").await?;
        assert_eq!(api_miss.status(), StatusCode::NOT_FOUND);
        assert!(!api_miss.headers().contains_key(CONTENT_SECURITY_POLICY));

        // Resolve both trust slots from the served shell so the asset names track the bundle.
        let shell = body_as_text(get_following_redirects(&client, "/docs/anything").await?).await?;
        let js_ref = Regex::new(r#"src="(/assets/[^"]+\.js)""#)?;
        let css_ref = Regex::new(r#"href="(/assets/[^"]+\.css)""#)?;
        let (_, [js]) = js_ref
            .captures(&shell)
            .expect("bundle JS reference")
            .extract();
        let (_, [css]) = css_ref
            .captures(&shell)
            .expect("bundle CSS reference")
            .extract();
        for path in [js, css] {
            let response = get_following_redirects(&client, path).await?;
            assert!(!response.headers().contains_key(CONTENT_SECURITY_POLICY));
        }
        Ok(())
    })
}

#[test]
fn b1_a_non_html_static_asset_carries_no_document_csp_including_on_a_conditional_re_request()
-> Result<(), BoxError> {
    shell_test(async |client| {
        let path = "/favicon.svg";
        let first = get_following_redirects(&client, path).await?;
        assert_eq!(first.status(), StatusCode::OK);
        assert!(!first.headers().contains_key(CONTENT_SECURITY_POLICY));

        // ETag wins when both validators exist. Without either there is no conditional case.
        let conditional = first
            .headers()
            .get(header::ETAG)
            .map(|value| (header::IF_NONE_MATCH, value))
            .or_else(|| {
                first
                    .headers()
                    .get(header::LAST_MODIFIED)
                    .map(|value| (header::IF_MODIFIED_SINCE, value))
            });
        if let Some((name, value)) = conditional {
            let response = get_following_redirects_with(path, async |target| {
                get_with_header(&client, target, name.clone(), value.clone()).await
            })
            .await?;
            assert!(!response.headers().contains_key(CONTENT_SECURITY_POLICY));
        }
        Ok(())
    })
}

#[test]
fn a_status_pages_json_error_envelope_carries_no_shell_csp_it_is_json_not_text_html()
-> Result<(), BoxError> {
    shell_test(async |client| {
        let response = get_following_redirects(&client, "/api/v1/nope").await?;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(!response.headers().contains_key(CONTENT_SECURITY_POLICY));
        Ok(())
    })
}

#[test]
fn the_inline_script_extractor_fails_closed_on_0_and_on_2_inline_scripts_and_yields_one_hash_for_the_fixture_shell()
-> Result<(), BoxError> {
    let invalid_shells: [&str; 2] = [
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shell-security-headers/no-inline-script.html"
        )),
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/shell-security-headers/two-inline-scripts.html"
        )),
    ];
    for html in invalid_shells {
        assert!(inline_script_hash(html).is_err());
    }
    let shell = bundled_shell_html(&EmbeddedFrontend::embedded()).expect("embedded index.html");
    assert!(inline_script_hash(&shell)?.starts_with("sha256-"));
    Ok(())
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn the_inline_script_extractor_fails_closed_on_0_and_on_2_inline_scripts_and_yields_one_hash_for_the_real_shell()
-> Result<(), BoxError> {
    // The shipped module has a src attribute and leaves exactly one inline bootstrap to hash.
    let shell = bundled_shell_html(&EmbeddedFrontend::embedded()).expect("embedded index.html");
    assert!(inline_script_hash(&shell)?.starts_with("sha256-"));
    Ok(())
}

fn shell_test(block: impl AsyncFnOnce(Router) -> Result<(), BoxError>) -> Result<(), BoxError> {
    rest_test(
        Path::new(DEMO_DOCS),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| block(client).await,
    )
}

fn shell_csp(response: &Response) -> Result<Option<&str>, BoxError> {
    Ok(response
        .headers()
        .get(CONTENT_SECURITY_POLICY)
        .map(HeaderValue::to_str)
        .transpose()?)
}

fn assert_companion_headers(response: &Response) {
    assert_eq!(
        response.headers()[header::REFERRER_POLICY],
        "strict-origin-when-cross-origin"
    );
    assert_eq!(response.headers()[X_CONTENT_TYPE_OPTIONS], "nosniff");
}

async fn get_with_header(
    client: &Router,
    path: &str,
    name: HeaderName,
    value: HeaderValue,
) -> Result<Response, BoxError> {
    let request = Request::get(path).header(name, value).body(Body::empty())?;
    Ok(client.clone().oneshot(request).await?)
}
