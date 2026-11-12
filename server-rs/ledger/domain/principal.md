# domain/principal test ledger

One row per Kotlin test that exercises this package's files. The first block lists the Kotlin tests in
`server/src/test/kotlin/com/plainbase/domain/principal/`. The second block lists two tests outside that directory
that exercise `SubjectKey.of` (one of them also `IdentityDigest`). Rust tests live in the `#[cfg(test)] mod tests` block of the
file they exercise.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ApiTokenMintTest.kt | mint emits a pb_<16-hex-id>_<43-char-base64url-secret> token | deferred | Needs `ApiTokenMinter`, a `frameworks/security` adapter that is not ported. |
| ApiTokenMintTest.kt | parse round-trips the id and a secret whose SHA-256 is the stored hash | deferred | Needs `ApiTokenMinter` and `TokenHasher` from `frameworks/security`, neither ported. |
| ApiTokenMintTest.kt | two mints differ (SecureRandom) | deferred | Needs `ApiTokenMinter`, a `frameworks/security` adapter that is not ported. |
| ApiTokenMintTest.kt | structurally invalid bearers parse to null, not thrown | `api_token::tests::structurally_invalid_bearers_parse_to_null_not_thrown` | |
| ApiTokenMintTest.kt | the documented format is enforced: non-hex / overlong id, wrong secret length, oversized bearer reject | `api_token::tests::the_documented_format_is_enforced_non_hex_overlong_id_wrong_secret_length_oversized_bearer_reject` | |
| ApiTokenMintTest.kt | a legit minted token (incl. a secret containing `_`) still parses to a 32-byte secret | `api_token::tests::a_legit_minted_token_incl_a_secret_containing_still_parses_to_a_32_byte_secret` | |
| PrincipalTest.kt | the sealed hierarchy exhausts Human / Agent / Anonymous (a when needs no else) | `principal::tests::the_sealed_hierarchy_exhausts_human_agent_anonymous_a_when_needs_no_else` | |
| PrincipalTest.kt | Human carries non-null issuer + externalId and has value equality | `principal::tests::human_carries_non_null_issuer_external_id_and_has_value_equality` | |
| PrincipalTest.kt | SubjectKey rejects blank issuer and id | `subject_key::tests::subject_key_rejects_blank_issuer_and_id` | |
| PrincipalTest.kt | Anonymous is a singleton (data object) | not applicable | `shouldBeSameInstanceAs` checks JVM object identity. A Rust unit variant has no identity to assert. |
| domain/service/DiscussionPolicyTest.kt | subject conversion matches persisted discussion digests | `subject_key::tests::subject_conversion_matches_persisted_discussion_digests` | Outside this directory. It exercises only `SubjectKey.of`, so it is ported here with the same inputs and expected values. |
| server/src/nativeTest/kotlin/com/plainbase/domain/discussion/DiscussionCodecNativeTest.kt (lines 16-27) | principalKeysMatchPersistedIdentityDigests | `subject_key::tests::principal_keys_match_persisted_identity_digests` (ported in part) | Outside this directory. The `SubjectKey.of` assertion (line 24) is ported with the same three cases (`builtin`/`u-1`, `token-1`, Anonymous). The `IdentityDigest.of` assertion (line 25) is deferred: `IdentityDigest` from `domain/discussion` is not ported (`identity_digest.rs` is still a skeleton). |

## Rust-only tests (no Kotlin counterpart)

| Rust file | Rust test | Reason |
| --- | --- | --- |
| api_token.rs | `final_character_pad_bits_padding_and_foreign_symbols_follow_kotlin_strict_decoding` | Pins the 64-case final-character table and the `=`, `+`, `/`, space, newline and `é` tails. Recorded from `Base64.UrlSafe.withPadding(ABSENT)` (kotlin-stdlib 2.4.20). |
| api_token.rs | `secret_with_equals_plus_or_slash_in_the_middle_does_not_parse` | Pins the URL-safe alphabet at a middle position, with a valid-token control. Kotlin rejects `=` (redundant pad), `+` and `/` (invalid symbol) at index 20 (kotlin-stdlib 2.4.20). |
| api_token.rs | `encode_token_id_is_lowercase_zero_padded_hex` | No Kotlin test covers `encodeTokenId` directly. Pins `toHexString` of bytes `00 ff 0a 80` as `00ff0a80` (kotlin-stdlib 2.4.20 on JDK 25.0.2). |
| api_token.rs | `encode_token_secret_is_base64url_without_padding` | No Kotlin test covers `encodeTokenSecret` directly. Pins `Base64.UrlSafe.withPadding(ABSENT).encode` of bytes 0 to 31 as `VALID_SECRET` and of `fb ff` as `-_8` (kotlin-stdlib 2.4.20 on JDK 25.0.2). |
| subject_key.rs | `of_rejects_blank_human_issuer_and_blank_agent_token_id` | No Kotlin test covers these two blank cases. Kotlin's `of` throws for both (`SubjectKey.kt:5-6`, `:10-14`). |

## Consumers outside this package

About 90 Kotlin test files outside `domain/principal/` name `Principal.`, `SubjectKey`, `parseToken`,
`PasswordHasher`, the token or session minters, or `hashCookie`. Each tests its own subject (a service, a route, a
repository, or a framework adapter), so its rows belong to that subject's ledger. Only the two tests in the second
block above exercise this package's own functions. Reproduce the list with:

```text
rg -l "parseToken|ParsedToken|encodeToken|MintedToken|TokenMinter|TokenSecretHasher|PasswordHasher|MintedSession|SessionTokenMinter|hashCookie|MintedSetupToken|SetupTokenMinter|SubjectKey|Principal\.|TOKEN_PREFIX|ApiTokenMinter|TokenHasher" server/src/test/kotlin/com/plainbase
```
