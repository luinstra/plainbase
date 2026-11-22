# domain/principal test ledger

One row per Kotlin test that exercises this package's files. The first block lists the Kotlin tests in
`server/src/test/kotlin/com/plainbase/domain/principal/`. The second block lists two tests outside that directory
that exercise `SubjectKey.of` (one of them also `IdentityDigest`). Rust tests live in the `#[cfg(test)] mod tests` block of the
file they exercise.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ApiTokenMintTest.kt | mint emits a pb_<16-hex-id>_<43-char-base64url-secret> token | `plainbase_security::api_token_minter::tests::mint_emits_a_pb_16_hex_id_43_char_base64url_secret_token` | Ported in `plainbase-security`, beside `ApiTokenMinter`; recorded in `ledger/security/security.md`. |
| ApiTokenMintTest.kt | parse round-trips the id and a secret whose SHA-256 is the stored hash | `plainbase_security::api_token_minter::tests::parse_round_trips_the_id_and_a_secret_whose_sha_256_is_the_stored_hash` | Ported in `plainbase-security`, beside `ApiTokenMinter` and `TokenHasher`; recorded in `ledger/security/security.md`. |
| ApiTokenMintTest.kt | two mints differ (SecureRandom) | `plainbase_security::api_token_minter::tests::two_mints_differ_secure_random` | Ported in `plainbase-security`, beside `ApiTokenMinter`; recorded in `ledger/security/security.md`. |
| ApiTokenMintTest.kt | structurally invalid bearers parse to null, not thrown | `api_token::tests::structurally_invalid_bearers_parse_to_null_not_thrown` | |
| ApiTokenMintTest.kt | the documented format is enforced: non-hex / overlong id, wrong secret length, oversized bearer reject | `api_token::tests::the_documented_format_is_enforced_non_hex_overlong_id_wrong_secret_length_oversized_bearer_reject` | |
| ApiTokenMintTest.kt | a legit minted token (incl. a secret containing `_`) still parses to a 32-byte secret | `api_token::tests::a_legit_minted_token_incl_a_secret_containing_still_parses_to_a_32_byte_secret` | |
| PrincipalTest.kt | the sealed hierarchy exhausts Human / Agent / Anonymous (a when needs no else) | `principal::tests::the_sealed_hierarchy_exhausts_human_agent_anonymous_a_when_needs_no_else` | |
| PrincipalTest.kt | Human carries non-null issuer + externalId and has value equality | `principal::tests::human_carries_non_null_issuer_external_id_and_has_value_equality` | |
| PrincipalTest.kt | SubjectKey rejects blank issuer and id | `subject_key::tests::subject_key_rejects_blank_issuer_and_id` | |
| PrincipalTest.kt | Anonymous is a singleton (data object) | not applicable | `shouldBeSameInstanceAs` checks JVM object identity. A Rust unit variant has no identity to assert. |
| domain/service/DiscussionPolicyTest.kt | subject conversion matches persisted discussion digests | `subject_key::tests::subject_conversion_matches_persisted_discussion_digests` | Outside this directory. It exercises only `SubjectKey.of`, so it is ported here with the same inputs and expected values. |
| server/src/nativeTest/kotlin/com/plainbase/domain/discussion/DiscussionCodecNativeTest.kt (lines 16-27) | principalKeysMatchPersistedIdentityDigests | `subject_key::tests::principal_keys_match_persisted_identity_digests` (ported in part) | Outside this directory. The `SubjectKey.of` assertion (line 24) is ported with the same three cases (`builtin`/`u-1`, `token-1`, Anonymous). The `IdentityDigest.of` assertion (line 25) is also ported in `discussion/identity_digest.rs::principal_keys_match_persisted_identity_digests`, recorded in `discussion.md`. |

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

## Round 6 U1a

This unit ports `Grants.kt` (`grants.rs`): `EditGrant`, `CreateGrant`, `ManageGrant`, `ApproveGrant` and
`DiscussionGrant`, each built only by `X::new(&GrantMint, ..)`, with a private field so a struct literal outside
`grants.rs` does not compile. `GrantMint` (`service/policy_service.rs`) has a private field too, so only
`policy_service.rs` can build one; `GrantMint::for_tests` and the five `*_for_tests` factories exist only under
`#[cfg(any(test, feature = "test-mint"))]`. Observed while porting: a struct literal of `GrantMint`, `EditGrant` and
`DiscussionGrant` written in `service/write_class.rs` fails with E0451 (private field), and a non-test call of
`grant_for_tests` without the feature fails with E0425. The compile-fail suite covers both error codes from outside the crate.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| GrantUnforgeabilityTest.kt | the scan sees the production tree and the grant + policy files (anti-vacuous floor) | not applicable | It keeps the scan below from passing over an empty tree. The constructor rule is a signature here, so there is no scan to guard. |
| GrantUnforgeabilityTest.kt | no production file outside PolicyService mints a grant or calls grantForTests* | `capabilities::the_capabilities_cannot_be_forged`, `release_graph::release_graph_excludes_test_mint` | Ported. The `grant_mint_literal` and `grant_literals` probes pin E0451 for the mint and all five grants outside the crate. The `grant_constructors` probe pins E0061 for each `new` call without a mint and E0277 for `Default` on the mint and all five grants, under both feature sets. The `without_test_mint/grant_test_factories` probe pins E0425 for all five free factories and E0599 for `GrantMint::for_tests`. The release graph test keeps `test-mint` out of the CLI and workspace normal/build graphs. A factory call in another crate's production code turns red in any build that resolves the domain without `test-mint`, always including the library-only workspace check (`cargo check --workspace`). In-crate `pub(crate)` widening and child modules of `policy_service` and `grants`, which can see their parent module's private fields, remain review items. Inside this crate, `impl Clone` plus `impl Copy` for `GrantMint` and for `EditGrant` compiled from `service/write_class.rs` (`Copy` checks no field privacy; the other three payload-free grants have the same shape), so code already holding a `&GrantMint` or `&EditGrant` could duplicate it, though not mint one. From another crate, `impl Clone for EditGrant` and `impl Default for GrantMint` fail with E0117. A crate that does not forbid unsafe code can `transmute` a `()` into the zero-sized `GrantMint`; workspace crates deny `unsafe_code`, and lifting that needs an `#[allow(` that intake rejects. Copying and transmuting remain review-fenced, as Kotlin's `internal` constructors are against reflection. |
| ChokePointArchitectureTest.kt | the scan sees every expected file in every registered root | not applicable | An anti-vacuous floor over the Kotlin route, MCP and protocol source inventory (`EXPECTED_FILES_BY_ROOT`). |
| ChokePointArchitectureTest.kt | no route-facing source references a raw mutator type, facade impl, or grant mint | deferred | Two halves. The grant-mint tokens (`EditGrant(` and the other constructors, the `*ForTests` factories) are replaced by the `GrantMint` signatures above. `plainbase-http` and `plainbase-protocol` exist. The raw-mutator dependency fence (`WritePipeline`, `ContentStore`, `IndexBuilder`, `ProposalRepository`, the guarded facades, `RestServices` named from routes, MCP and protocol code) depends on porting the complete route-facing tree. |

Left out: tests that call the grant factories or `PolicyService` to obtain a grant as an argument for another subject
(WritePipelineTest and the other WritePipeline suites, ProposalServiceTest, DiscussionWriterTest, the IndexBuilder and search
retirement suites, PolicyServiceTest, CheckApproveMatrixTest, the facade and route suites, NativeRestWiring). Their rows
belong to those subjects. Reproduce with:

```text
rg -l "grantForTests|createGrantForTests|manageGrantForTests|approveGrantForTests|discussionGrantForTests|EditGrant|CreateGrant|ManageGrant|ApproveGrant|DiscussionGrant" server/src/test/kotlin server/src/nativeTest/kotlin
```

Rust-only tests (no Kotlin counterpart):

- `grants::tests::the_discussion_test_factory_roots_the_grant_and_requires_no_ownership` (Grants.kt:53-54)
- `grants::tests::a_minted_discussion_grant_keeps_the_facts_the_gate_gave_it` (the readers return what PolicyService.kt:123
  passes)
- `grants::tests::the_payload_free_test_factories_build_their_grants`
