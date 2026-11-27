use base64::{Engine as _, engine::general_purpose::STANDARD};
use plainbase_http::inline_script_hash;
use sha2::{Digest, Sha256};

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
