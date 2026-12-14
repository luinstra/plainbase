//! Canonicalizes and signs S3 requests with AWS Signature Version 4.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use hmac::{Hmac, KeyInit, Mac};
use plainbase_domain::compat;
use plainbase_domain::content::PercentCoding;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Header-based, single-chunk AWS SigV4 for S3, without an SDK. S3 paths are single-encoded;
/// query pairs use the same encoder, sorted by encoded name then value. Every supplied header is
/// signed. The explicit payload digest is required by R2, so UNSIGNED-PAYLOAD is not offered.
/// STS tokens, streaming signatures and presigned URLs are outside this subset.
/// Published AWS vectors pin crypto and UTF-8 encoding in native Rust tests.
pub struct SigV4Signer {
    access_key_id: String,
    secret_access_key: Zeroizing<String>,
    region: String,
    service: String,
}

impl fmt::Debug for SigV4Signer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigV4Signer")
            .field("access_key_id", &self.access_key_id)
            .field("region", &self.region)
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

/// Authorization goes on the wire; the other artifacts expose canonicalization for verification.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Signed {
    pub authorization: String,
    pub canonical_request: String,
    pub string_to_sign: String,
    pub signature: String,
}

impl SigV4Signer {
    const ALGORITHM: &str = "AWS4-HMAC-SHA256";

    /// Pass `s3` to sign for S3.
    pub fn new(
        access_key_id: String,
        secret_access_key: String,
        region: String,
        service: String,
    ) -> Self {
        Self {
            access_key_id,
            secret_access_key: Zeroizing::new(secret_access_key),
            region,
            service,
        }
    }

    /// `canonical_path` is already encoded; query pairs are raw. Headers contain the exact values
    /// to send, including host, x-amz-date and x-amz-content-sha256. `amz_date` is UTC basic ISO time.
    /// Header pairs retain the caller's map iteration order for names that lowercase identically.
    pub fn sign(
        &self,
        method: &str,
        canonical_path: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        payload_sha256: &str,
        amz_date: &str,
    ) -> Signed {
        let mut query: Vec<_> = query
            .iter()
            .map(|(name, value)| {
                (
                    PercentCoding::encode_segment(name),
                    PercentCoding::encode_segment(value),
                )
            })
            .collect();
        // Encoded query strings are ASCII, so byte order equals UTF-16 order.
        query.sort();
        let canonical_query = query
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("&");
        let mut canonical_headers: Vec<_> = headers
            .iter()
            .map(|(name, value)| {
                // Header trimming includes U+001C..U+001F and excludes U+0085.
                let value = compat::trim(value);
                // Collapse only spaces and tabs, not all whitespace.
                let mut normalized = String::with_capacity(value.len());
                let mut in_run = false;
                for c in value.chars() {
                    let space = matches!(c, ' ' | '\t');
                    if !space || !in_run {
                        normalized.push(if space { ' ' } else { c });
                    }
                    in_run = space;
                }
                // The domain helper supplies the required root-locale lowercase tables.
                (compat::lowercase(name), normalized)
            })
            .collect();
        // Sort lowercase names by UTF-16 units; stable sorting preserves case-collision order.
        canonical_headers.sort_by(|a, b| compat::cmp_utf16(&a.0, &b.0));
        let signed_header_names = canonical_headers
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(";");
        let mut canonical_request = format!("{method}\n{canonical_path}\n{canonical_query}\n");
        for (name, value) in canonical_headers {
            canonical_request.push_str(&name);
            canonical_request.push(':');
            canonical_request.push_str(&value);
            canonical_request.push('\n');
        }
        canonical_request.push('\n');
        canonical_request.push_str(&signed_header_names);
        canonical_request.push('\n');
        canonical_request.push_str(payload_sha256);

        let date_stamp = amz_date.split_once('T').map_or(amz_date, |(date, _)| date);
        let scope = format!("{date_stamp}/{}/{}/aws4_request", self.region, self.service);
        let string_to_sign = format!(
            "{}\n{amz_date}\n{scope}\n{}",
            Self::ALGORITHM,
            Self::sha256_hex(canonical_request.as_bytes())
        );
        let mut signing_key = {
            let initial_key = Zeroizing::new(format!("AWS4{}", self.secret_access_key.as_str()));
            Zeroizing::new(Self::hmac_sha256(
                initial_key.as_bytes(),
                date_stamp.as_bytes(),
            ))
        };
        for part in [&self.region, &self.service, "aws4_request"] {
            signing_key = Zeroizing::new(Self::hmac_sha256(signing_key.as_ref(), part.as_bytes()));
        }
        let signature = Self::to_hex(&Self::hmac_sha256(
            signing_key.as_ref(),
            string_to_sign.as_bytes(),
        ));
        let authorization = format!(
            "{} Credential={}/{scope}, SignedHeaders={signed_header_names}, Signature={signature}",
            Self::ALGORITHM,
            self.access_key_id
        );
        Signed {
            authorization,
            canonical_request,
            string_to_sign,
            signature,
        }
    }

    /// Encode each slash-separated segment once, preserving separators and supplying a leading slash.
    pub fn uri_encode_path(key: &str) -> String {
        format!("/{}", PercentCoding::encode_path(key))
    }

    pub fn sha256_hex(bytes: &[u8]) -> String {
        Self::to_hex(&Sha256::digest(bytes))
    }

    /// Stream the file hash with bounded memory so a large disaster-recovery bundle cannot OOM.
    // Preserve I/O errors so bundle shipping can warn and retry later.
    pub fn sha256_hex_of_file(path: &Path) -> io::Result<String> {
        let mut input = File::open(path)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            let read = match input.read(&mut buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        Ok(Self::to_hex(&digest.finalize()))
    }

    fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
        // Hmac<Sha256> accepts every key length, so InvalidLength cannot occur for this type.
        let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
        mac.update(message);
        mac.finalize().into_bytes().into()
    }

    fn to_hex(bytes: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut hex = String::with_capacity(bytes.len() * 2);
        for &byte in bytes {
            hex.push(char::from(HEX[usize::from(byte >> 4)]));
            hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
        hex
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMZ_DATE: &str = "20130524T000000Z";
    const HOST: &str = "examplebucket.s3.amazonaws.com";

    fn signer() -> SigV4Signer {
        SigV4Signer::new(
            "AKIAIOSFODNN7EXAMPLE".into(),
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
            "us-east-1".into(),
            "s3".into(),
        )
    }

    fn sign_query(query: &[(&str, &str)]) -> Signed {
        let empty_payload = SigV4Signer::sha256_hex(&[]);
        signer().sign(
            "GET",
            "/",
            query,
            &[
                ("host", HOST),
                ("x-amz-content-sha256", &empty_payload),
                ("x-amz-date", AMZ_DATE),
            ],
            &empty_payload,
            AMZ_DATE,
        )
    }

    #[test]
    fn published_get_object_vector_signature_canonical_request_and_string_to_sign() {
        let empty_payload = SigV4Signer::sha256_hex(&[]);
        let signed = signer().sign(
            "GET",
            &SigV4Signer::uri_encode_path("test.txt"),
            &[],
            &[
                ("host", HOST),
                ("range", "bytes=0-9"),
                ("x-amz-content-sha256", &empty_payload),
                ("x-amz-date", AMZ_DATE),
            ],
            &empty_payload,
            AMZ_DATE,
        );
        assert_eq!(
            signed.canonical_request,
            format!(
                "GET\n/test.txt\n\nhost:examplebucket.s3.amazonaws.com\nrange:bytes=0-9\nx-amz-content-sha256:{empty_payload}\nx-amz-date:{AMZ_DATE}\n\nhost;range;x-amz-content-sha256;x-amz-date\n{empty_payload}"
            )
        );
        assert_eq!(
            signed.string_to_sign,
            "AWS4-HMAC-SHA256\n20130524T000000Z\n20130524/us-east-1/s3/aws4_request\n7344ae5b7ee6c3e7e6b0fe0640412a37625d1fbfff95c48bbb2dc43964946972"
        );
        assert_eq!(
            signed.signature,
            "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
        assert_eq!(
            signed.authorization,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn published_put_object_vector_non_empty_payload_hash_and_a_percent_encoded_key() {
        let payload = SigV4Signer::sha256_hex(b"Welcome to Amazon S3.");
        assert_eq!(
            payload,
            "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072"
        );
        let signed = signer().sign(
            "PUT",
            &SigV4Signer::uri_encode_path("test$file.text"),
            &[],
            &[
                ("host", HOST),
                ("date", "Fri, 24 May 2013 00:00:00 GMT"),
                ("x-amz-content-sha256", &payload),
                ("x-amz-date", AMZ_DATE),
                ("x-amz-storage-class", "REDUCED_REDUNDANCY"),
            ],
            &payload,
            AMZ_DATE,
        );
        assert_eq!(
            compat::lines(&signed.canonical_request).nth(1).unwrap(),
            "/test%24file.text"
        );
        assert_eq!(
            signed.signature,
            "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd"
        );
    }

    #[test]
    fn published_get_lifecycle_vector_a_query_parameter_with_an_empty_value() {
        let signed = sign_query(&[("lifecycle", "")]);
        assert_eq!(
            compat::lines(&signed.canonical_request).nth(2).unwrap(),
            "lifecycle="
        );
        assert_eq!(
            signed.signature,
            "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543"
        );
    }

    #[test]
    fn published_list_objects_vector_query_pairs_sort_by_encoded_key() {
        // Unsorted input ensures this vector observes query sorting.
        let signed = sign_query(&[("prefix", "J"), ("max-keys", "2")]);
        assert_eq!(
            compat::lines(&signed.canonical_request).nth(2).unwrap(),
            "max-keys=2&prefix=J"
        );
        assert_eq!(
            signed.signature,
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"
        );
    }

    #[test]
    fn header_names_lowercase_and_sort_values_trim_and_collapse_inner_whitespace() {
        let empty_payload = SigV4Signer::sha256_hex(&[]);
        let signed = signer().sign(
            "GET",
            "/",
            &[],
            &[
                ("X-Amz-Date", AMZ_DATE),
                ("Host", HOST),
                ("X-Amz-Content-Sha256", &empty_payload),
                ("If-Match", "  \"abc\"  \t def  "),
            ],
            &empty_payload,
            AMZ_DATE,
        );
        let lines: Vec<_> = compat::lines(&signed.canonical_request).collect();
        assert_eq!(lines[3], format!("host:{HOST}"));
        assert_eq!(lines[4], "if-match:\"abc\" def");
        assert_eq!(lines[8], "host;if-match;x-amz-content-sha256;x-amz-date");
    }

    #[test]
    fn key_encoding_unreserved_kept_everything_else_utf_8_percent_encoded_uppercase_slashes_preserved()
     {
        for (key, encoded) in [
            ("a/b/c.md", "/a/b/c.md"),
            ("sp ace/pl+us/ti~lde._-", "/sp%20ace/pl%2Bus/ti~lde._-"),
            (
                "ドキュメント.md",
                "/%E3%83%89%E3%82%AD%E3%83%A5%E3%83%A1%E3%83%B3%E3%83%88.md",
            ),
            ("a&b=c?#.md", "/a%26b%3Dc%3F%23.md"),
            // S3 encodes a literal percent once, never re-encoding the produced escape.
            ("100%.md", "/100%25.md"),
        ] {
            assert_eq!(SigV4Signer::uri_encode_path(key), encoded);
        }
    }

    #[test]
    fn query_value_encoding_covers_the_continuation_token_alphabet() {
        let signed = sign_query(&[
            ("continuation-token", "1/wJalr+XUtnFEMI="),
            ("list-type", "2"),
        ]);
        assert_eq!(
            compat::lines(&signed.canonical_request).nth(2).unwrap(),
            "continuation-token=1%2FwJalr%2BXUtnFEMI%3D&list-type=2"
        );
    }

    #[test]
    fn headers_are_lowercased_before_sorting_and_case_collisions_keep_insertion_order() {
        let signed = signer().sign(
            "GET",
            "/",
            &[],
            &[("a", "first"), ("Z", "last"), ("A", "second")],
            "hash",
            AMZ_DATE,
        );
        assert_eq!(
            signed.canonical_request,
            "GET\n/\n\na:first\na:second\nz:last\n\na;a;z\nhash"
        );
    }

    #[test]
    fn unicode_header_names_use_root_lowercase_and_utf16_order() {
        let signed = signer().sign(
            "GET",
            "/",
            &[],
            &[
                ("\u{e000}", "bmp"),
                ("\u{10000}", "supplementary"),
                ("İ", "dotted"),
            ],
            "hash",
            AMZ_DATE,
        );
        assert_eq!(
            signed.canonical_request,
            "GET\n/\n\ni\u{307}:dotted\n\u{10000}:supplementary\n\u{e000}:bmp\n\ni\u{307};\u{10000};\u{e000}\nhash"
        );
    }

    #[test]
    fn header_values_trim_edge_whitespace_and_only_collapse_ascii_whitespace_inside() {
        let signed = signer().sign(
            "GET",
            "/",
            &[],
            &[("test", "\u{1c}\u{a0}a\t  b\u{a0}c\nd\u{85}\u{1f}")],
            "hash",
            AMZ_DATE,
        );
        assert_eq!(
            signed.canonical_request,
            "GET\n/\n\ntest:a b\u{a0}c\nd\u{85}\n\ntest\nhash"
        );
    }

    #[test]
    fn query_sorts_encoded_names_then_encoded_values_and_keeps_duplicates() {
        let signed = sign_query(&[("a", "z"), ("é", "/"), ("a", "é"), ("a", "é")]);
        assert_eq!(
            compat::lines(&signed.canonical_request).nth(2).unwrap(),
            "%C3%A9=%2F&a=%C3%A9&a=%C3%A9&a=z"
        );
        assert_eq!(SigV4Signer::uri_encode_path("/a//b/"), "//a//b/");
        assert_eq!(SigV4Signer::uri_encode_path(""), "/");
    }

    #[test]
    fn file_hash_streams_multiple_chunks_and_preserves_io_failures() {
        let directory = std::env::temp_dir().join(format!(
            "plainbase-sigv4-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("bundle");
        let result = (|| -> io::Result<()> {
            let body: Vec<u8> = (0..200_000).map(|i| (i * 31 % 251) as u8).collect();
            std::fs::write(&path, &body)?;
            assert_eq!(
                SigV4Signer::sha256_hex_of_file(&path)?,
                SigV4Signer::sha256_hex(&body)
            );
            std::fs::write(&path, [])?;
            assert_eq!(
                SigV4Signer::sha256_hex_of_file(&path)?,
                SigV4Signer::sha256_hex(&[])
            );
            let missing = SigV4Signer::sha256_hex_of_file(&directory.join("absent")).unwrap_err();
            assert_eq!(missing.kind(), io::ErrorKind::NotFound);
            assert!(SigV4Signer::sha256_hex_of_file(&directory).is_err());
            Ok(())
        })();
        std::fs::remove_dir_all(&directory).unwrap();
        result.unwrap();
    }
}
