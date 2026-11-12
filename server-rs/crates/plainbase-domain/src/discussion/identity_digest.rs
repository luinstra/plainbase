//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/IdentityDigest.kt`.

use sha2::{Digest, Sha256};

use crate::principal::SubjectKey;

/// The actor `key` on the wire: `sha256:` and the lowercase hex SHA-256 of the length-prefixed issuer and id.
pub struct IdentityDigest;

impl IdentityDigest {
    pub fn of(key: &SubjectKey) -> String {
        // Kotlin's `encodeToByteArray` is UTF-8 and replaces a lone surrogate with `?`, so `"a\uD800"` digests as
        // `"a?"`. A Rust string cannot hold a lone surrogate; code that decodes key text from UTF-16 decides that case.
        let issuer = key.issuer().as_bytes();
        let id = key.id().as_bytes();
        let mut digest = Sha256::new();
        digest.update(length_prefix(issuer));
        digest.update(issuer);
        digest.update(length_prefix(id));
        digest.update(id);
        let hex: String = digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("sha256:{hex}")
    }
}

/// `ByteBuffer.allocate(4).putInt(size)`: the byte count as a big-endian 32-bit integer.
fn length_prefix(bytes: &[u8]) -> [u8; 4] {
    // hazard 14: Kotlin's array `size` is an Int, so no Kotlin key part exceeds i32 either.
    i32::try_from(bytes.len())
        .expect("a subject key part is shorter than 2^31 bytes")
        .to_be_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kt;
    use crate::principal::{Agent, Human, Principal};

    // DiscussionCodecNativeTest.
    #[test]
    fn principal_keys_match_persisted_identity_digests() {
        let cases = [
            (
                Principal::Human(Human {
                    issuer: "builtin".to_owned(),
                    external_id: "u-1".to_owned(),
                }),
                SubjectKey::new("builtin", "u-1").unwrap(),
            ),
            (
                Principal::Agent(Agent {
                    token_id: "token-1".to_owned(),
                }),
                SubjectKey::new("agent", "token-1").unwrap(),
            ),
            (
                Principal::Anonymous,
                SubjectKey::new("anonymous", "local").unwrap(),
            ),
        ];
        for (principal, persisted) in &cases {
            assert_eq!(*persisted, SubjectKey::of(principal).unwrap());
            assert_eq!(
                IdentityDigest::of(persisted),
                IdentityDigest::of(&SubjectKey::of(principal).unwrap())
            );
        }
    }

    // RowDerivationTest.
    #[test]
    fn identity_digest_encodings_are_unambiguous() {
        let first = IdentityDigest::of(&SubjectKey::new("a\u{0000}b", "c").unwrap());
        let second = IdentityDigest::of(&SubjectKey::new("a", "b\u{0000}c").unwrap());

        assert!(first.starts_with("sha256:"));
        assert_eq!(kt::utf16_len(&first), 71);
        assert_ne!(first, second);
    }

    // Not in the Kotlin suite. Expected digests from the compiled Kotlin `IdentityDigest.of` on JDK 25.0.2.
    #[test]
    fn digests_match_the_kotlin_values() {
        let cases = [
            (
                "builtin",
                "owner",
                "870899fd1a549e1f228e2ea55ea0d596086ad381ede828df5593388d8ce74e72",
            ),
            (
                "agent",
                "token-1",
                "0e1a2aaebc7223aa963b2fec2ab9bebd3f6590ef46530a5a5592406f06b3791a",
            ),
            (
                "anonymous",
                "local",
                "a00bc793d080a28157d5398698abf9ea0983462ab75bc3ec663570fa186e001b",
            ),
            (
                "a\u{0000}b",
                "c",
                "749a6ca44b18c32d6577cc9ade061d8f9db6e79773dde38fe47676e2d9be6465",
            ),
            (
                "a",
                "b\u{0000}c",
                "fdef16d9c2a3b06aed071e55c003d60de714ea09bcf5198e1474ce0c917efec4",
            ),
            (
                "issuer",
                "caf\u{e9} \u{1F600} \u{6F22}",
                "c7ef017660f21a2795934f47115b38d16d2c766ed50d007aa48dbf839e157ee2",
            ),
            (
                "discussion-world",
                "writer",
                "cbddea45a91bccda3dce42d15a9895097bb322464722a51a958de6969a302195",
            ),
        ];
        for (issuer, id, hex) in cases {
            assert_eq!(
                IdentityDigest::of(&SubjectKey::new(issuer, id).unwrap()),
                format!("sha256:{hex}"),
                "{issuer:?} {id:?}"
            );
        }
    }
}
