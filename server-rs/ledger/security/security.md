# security/security test ledger

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/security/TokenHasherTest.kt | SHA-256 of a known secret matches the frozen golden digest | `token_hasher::tests::sha_256_of_a_known_secret_matches_the_frozen_golden_digest` | Same secret bytes and frozen raw SHA-256. |
| frameworks/security/TokenHasherTest.kt | verify accepts the correct secret and rejects a wrong one | `token_hasher::tests::verify_accepts_the_correct_secret_and_rejects_a_wrong_one` | Same correct and wrong secrets. |
| frameworks/security/TokenHasherTest.kt | verify against a null stored hash (unknown id) returns false and still executes the dummy compare | `token_hasher::tests::verify_against_a_null_stored_hash_unknown_id_returns_false_and_still_executes_the_dummy_compare` | Same input and result. Like Kotlin's unit test, the assertion alone does not count compares; the implementation has one fixed-size compare. |
| frameworks/security/TokenHasherTest.kt | a stored hash of the wrong length verifies false via the dummy compare (no length oracle) | `token_hasher::tests::a_stored_hash_of_the_wrong_length_verifies_false_via_the_dummy_compare_no_length_oracle` | Same 16-byte, 64-byte and correct-digest-prefix inputs. |
| domain/principal/ApiTokenMintTest.kt | mint emits a pb_<16-hex-id>_<43-char-base64url-secret> token | `api_token_minter::tests::mint_emits_a_pb_16_hex_id_43_char_base64url_secret_token` | Resolves the deferred adapter row in domain/principal.md. Whole-string length and alphabet assertions replace the regex. |
| domain/principal/ApiTokenMintTest.kt | parse round-trips the id and a secret whose SHA-256 is the stored hash | `api_token_minter::tests::parse_round_trips_the_id_and_a_secret_whose_sha_256_is_the_stored_hash` | Resolves the deferred adapter row in domain/principal.md using the real CSPRNG and hasher. |
| domain/principal/ApiTokenMintTest.kt | two mints differ (SecureRandom) | `api_token_minter::tests::two_mints_differ_secure_random` | Resolves the deferred adapter row in domain/principal.md using the OS CSPRNG. |
| domain/principal/ApiTokenMintTest.kt | structurally invalid bearers parse to null, not thrown | not applicable | Already ported in domain `api_token::tests::structurally_invalid_bearers_parse_to_null_not_thrown`; no minter called. |
| domain/principal/ApiTokenMintTest.kt | the documented format is enforced: non-hex / overlong id, wrong secret length, oversized bearer reject | not applicable | Already ported in domain `api_token::tests::the_documented_format_is_enforced_non_hex_overlong_id_wrong_secret_length_oversized_bearer_reject`; no minter called. |
| domain/principal/ApiTokenMintTest.kt | a legit minted token (incl. a secret containing `_`) still parses to a 32-byte secret | not applicable | Already ported in domain `api_token::tests::a_legit_minted_token_incl_a_secret_containing_still_parses_to_a_32_byte_secret`; the input is a literal and no minter is called. |
| domain/service/SecretHygieneTest.kt | mint and authenticate never log the plaintext or the secret segment | deferred | Needs the SQL repository and a Rust log-capture harness, neither available to this crate. These adapters emit no log records and expose no secret-bearing Debug implementation. |
| nativeTest/frameworks/ktor/TokenAntiEnumerationTest.kt | unknown-id and wrong-secret are HTTP-indistinguishable and both run the compare once | deferred | Needs the unported HTTP extraction/application harness and SQL repository; unit assertions are not HTTP or compare-count evidence. |
| nativeTest/frameworks/cli/MintTokenCommandNativeTest.kt | admin mint-token prints a recoverable token whose plaintext is never persisted | deferred | Needs the CLI invocation/stdout harness and on-disk SQL repository, outside this job. |
| frameworks/cli/SetupTokenCommandTest.kt | setup-token mints on an empty builtin DB and the printed token consumes successfully | deferred | Needs the CLI invocation/output harness and on-disk SQL repository, outside this job. |

The other service, route, policy and repository tests that construct these adapters use them as fixture providers
for their own subjects. Their ledger rows remain with those subjects. No domain ledger or other crate was edited.

Rust-only tests:

- `api_token_minter::tests::fixed_random_bytes_match_jvm_token_text_hash_and_csrf`: nine vectors produced by
  `crates/plainbase-security/tests/fixtures/TokenOracle.java` against the existing compiled Kotlin distribution at
  `/Volumes/Dock/Dev/GitHub/luinstra/plainbase/server/build/install/plainbase/lib/*`, JDK 25.0.2 and kotlin-stdlib
  2.4.20. Inspected `javap -c -p` for all four concrete classes against the assigned source. Starts 0, 128 and 248
  cover low bytes, high-bit bytes, wraparound, lowercase hex, URL-safe alphabet, absent padding, API raw-secret
  hashing, session/setup encoded-string hashing, and independent raw CSRF bytes. The TSV is read by the Rust test.
- `session_token_minter::tests::default_mints_distinct_cookies_and_independent_raw_csrf_tokens`: exercises the real OS
  random source, session string hashing and separate CSRF draws.
- `setup_token_minter::tests::default_mints_distinct_setup_tokens_and_hashes_the_token_string`: exercises the real OS
  random source and setup string hashing.

Random-source exhaustion is not induced. The existing domain minter signatures are infallible, so an OS-random
failure panics rather than issuing a credential. Kotlin SecureRandom provider exceptions and their exact messages
are JVM-specific and are not reproduced. No timing claim is based on wall-clock measurements.

Validation mutation: removed `TOKEN_PREFIX` from the API mint's formatting expression. The focused
`fixed_random_bytes_match_jvm_token_text_hash_and_csrf` test failed (exit 101) on the first Kotlin vector's plaintext,
with `0001020304050607_...` rather than `pb_0001020304050607_...`. Restored the expression by editing.
