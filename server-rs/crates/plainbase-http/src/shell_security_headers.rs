//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/ShellSecurityHeaders.kt`.

use std::sync::LazyLock;

use axum::response::Response;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use http::{HeaderValue, header};
use plainbase_domain::kt;
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::routes::{
    CONTENT_SECURITY_POLICY, EmbeddedFrontend, X_CONTENT_TYPE_OPTIONS, bundle_resource_bytes,
};

/// Prepare the shell header before serving, so a broken bootstrap cannot leave the shell unprotected.
pub fn install_shell_security_headers(
    frontend: &EmbeddedFrontend,
) -> Result<Option<HeaderValue>, InlineScriptHashError> {
    let Some(html) = bundled_shell_html(frontend) else {
        tracing::warn!(
            "SPA shell (static/index.html) is not bundled; skipping the shell Content-Security-Policy plugin"
        );
        return Ok(None);
    };
    let hash = inline_script_hash(&html)?;
    let csp = HeaderValue::try_from(build_shell_csp(&hash))
        .expect("the shell policy consists of fixed ASCII directives and a base64 hash");
    Ok(Some(csp))
}

/// The content type covers both the shell and bundle routes, including paths resembling API prefixes.
/// A handler's existing policy wins, including the asset sandbox. Responses without HTML metadata
/// skip the stamp, so a 304 can reuse the policy from the cached response.
pub fn shell_security_headers_plugin(shell_csp: &HeaderValue, mut response: Response) -> Response {
    let headers = response.headers_mut();
    if !headers.contains_key(CONTENT_SECURITY_POLICY)
        && headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|media_type| media_type.trim_ascii().eq_ignore_ascii_case("text/html"))
    {
        headers.insert(CONTENT_SECURITY_POLICY, shell_csp.clone());
        headers.append(
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        );
        headers.append(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    }
    response
}

/// Inline styles support CodeMirror's runtime styles. Browser smoke tests use the real policy so a
/// violation can be addressed in its specific directive. HTTPS images support Markdown and `data:`
/// covers inlined CSS assets. Plain HTTP would be mixed content on HTTPS. `frame-ancestors` alone
/// governs framing so that same-origin embedding works without a conflicting `X-Frame-Options`.
/// Same-origin script sources include uploaded assets. The Markdown sanitizer prevents injecting
/// their script tags, since an asset's sandbox only controls navigation to its own document.
pub fn build_shell_csp(script_hash: &str) -> String {
    format!(
        "default-src 'self'; script-src 'self' '{script_hash}'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: https:; font-src 'self'; connect-src 'self'; object-src 'none'; \
         base-uri 'self'; frame-ancestors 'self'"
    )
}

#[derive(Debug, thiserror::Error)]
#[error(
    "Expected exactly one inline executable <script> in the SPA shell to hash-pin, found {found} \
     \u{2014} the single-hash CSP gate fails closed rather than ship a wrong/incomplete script-src"
)]
pub struct InlineScriptHashError {
    pub found: usize,
}

/// Hash the one inline executable script's verbatim UTF-8 body. Build-time whitespace changes
/// affect the hash, and more than one inline script would leave the policy incomplete.
pub fn inline_script_hash(shell_html: &str) -> Result<String, InlineScriptHashError> {
    let mut bodies = SCRIPT_TAG.captures_iter(shell_html).filter_map(|captures| {
        let (_, [attrs, body]) = captures.extract();
        is_inline_executable(attrs).then_some(body)
    });
    let first = bodies.next();
    let remaining = bodies.count();
    match (first, remaining) {
        (Some(body), 0) => Ok(format!(
            "sha256-{}",
            STANDARD.encode(Sha256::digest(body.as_bytes()))
        )),
        _ => Err(InlineScriptHashError {
            found: usize::from(first.is_some()) + remaining,
        }),
    }
}

static SCRIPT_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<script(?P<attrs>[^>]*)>(?P<body>.*?)</script>")
        .expect("the fixed script-tag pattern is valid")
});

// Standalone attributes start at the beginning or after whitespace, so `data-src` and `data-type`
// cannot impersonate them. The original attribute grammar uses ASCII regex whitespace.
static SRC_ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|(?-u:\s))src(?-u:\s)*=").expect("the fixed src pattern is valid")
});
static TYPE_ATTR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(?:^|(?-u:\s))type(?-u:\s)*=(?-u:\s)*["']?([^"'\x09-\x0D >]*)"#)
        .expect("the fixed type pattern is valid")
});

fn is_inline_executable(attrs: &str) -> bool {
    if SRC_ATTR.is_match(attrs) {
        return false;
    }
    TYPE_ATTR.captures(attrs).is_none_or(|captures| {
        let (_, [content_type]) = captures.extract();
        // Empty and absent types are classic scripts. JSON and other data blocks cannot execute.
        matches!(
            kt::lowercase(kt::trim(content_type)).as_str(),
            "" | "module"
                | "text/javascript"
                | "application/javascript"
                | "text/ecmascript"
                | "application/ecmascript"
        )
    })
}

#[must_use]
pub fn bundled_shell_html(frontend: &EmbeddedFrontend) -> Option<String> {
    bundle_resource_bytes(frontend, "index.html").map(kt::decode_to_string)
}
