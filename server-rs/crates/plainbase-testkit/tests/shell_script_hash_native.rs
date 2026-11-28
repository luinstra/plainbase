//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/ShellScriptHashNativeTest.kt`.
//!
//! Exercise the charset boundary between the embedded bytes and the inline bootstrap hash.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use plainbase_http::routes::{EmbeddedFrontend, bundle_resource_bytes};
use plainbase_http::{bundled_shell_html, inline_script_hash};
use regex::Regex;
use sha2::{Digest, Sha256};

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn embedded_bootstrap_hash_matches_body_bytes() {
    let frontend = EmbeddedFrontend::embedded();
    let bytes = bundle_resource_bytes(&frontend, "index.html").expect("embedded index.html");
    let shell = bundled_shell_html(&frontend).expect("decoded index.html");
    let opening = b"<script>";
    let closing = b"</script>";
    let start = index_of_sequence(bytes, opening, 0) + opening.len();
    let end = index_of_sequence(bytes, closing, start);
    let body = &bytes[start..end];

    let script = Regex::new(r"(?s)<script(?<attrs>[^>]*)>(?<body>.*?)</script>").unwrap();
    let inline: Vec<_> = script
        .captures_iter(&shell)
        .filter(|tag| tag["attrs"].is_empty())
        .collect();
    let [script] = inline.as_slice() else {
        panic!(
            "expected one script without attributes, found {}",
            inline.len()
        );
    };
    assert_eq!(body, script["body"].as_bytes());
    assert_eq!(script_hash(body), inline_script_hash(&shell).unwrap());
}

#[test]
fn non_ascii_bootstrap_hash_uses_utf8_bytes() {
    let fixture = include_str!("fixtures/shell_script_hash_native/non-ascii-bootstrap.tsv");
    assert_eq!(fixture.lines().count(), 1);
    let case = fixture.lines().next().unwrap();
    let separator = index_of_sequence(case.as_bytes(), b"\t", 0);
    let (shell, hex_body) = case.split_at(separator);
    let body: Vec<u8> = hex_body
        .split_ascii_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect();

    assert_eq!(inline_script_hash(shell).unwrap(), script_hash(&body));
}

fn index_of_sequence(bytes: &[u8], needle: &[u8], start: usize) -> usize {
    start
        + bytes[start..]
            .windows(needle.len())
            .position(|window| window == needle)
            .unwrap()
}

fn script_hash(body: &[u8]) -> String {
    format!("sha256-{}", STANDARD.encode(Sha256::digest(body)))
}
