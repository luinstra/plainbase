# security/security test ledger

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/security/TokenHasherTest.kt | SHA-256 of a known secret matches the frozen golden digest | `token_hasher::tests::sha_256_of_a_known_secret_matches_the_frozen_golden_digest` | Same secret bytes and frozen raw SHA-256. |
| frameworks/security/TokenHasherTest.kt | verify accepts the correct secret and rejects a wrong one | `token_hasher::tests::verify_accepts_the_correct_secret_and_rejects_a_wrong_one` | Same correct and wrong secrets. |
| frameworks/security/TokenHasherTest.kt | verify against a null stored hash (unknown id) returns false and still executes the dummy compare | `token_hasher::tests::verify_against_a_null_stored_hash_unknown_id_returns_false_and_still_executes_the_dummy_compare` | Same input and false result. A `#[cfg(test)]` recorder in the private compare helper captures each compare's operands; the test asserts exactly one 32-byte compare, of the secret's SHA-256 against the all-zero dummy. Other builds only compare: the recorder is not compiled outside this crate's unit tests, and nothing public changed. Seen red with a missing stored hash refused before the compare (no compare recorded, result still false). |
| frameworks/security/TokenHasherTest.kt | a stored hash of the wrong length verifies false via the dummy compare (no length oracle) | `token_hasher::tests::a_stored_hash_of_the_wrong_length_verifies_false_via_the_dummy_compare_no_length_oracle` | Same 16-byte, 64-byte and correct-digest-prefix inputs. |
| domain/principal/ApiTokenMintTest.kt | mint emits a pb_<16-hex-id>_<43-char-base64url-secret> token | `api_token_minter::tests::mint_emits_a_pb_16_hex_id_43_char_base64url_secret_token` | Resolves the deferred adapter row in domain/principal.md. Whole-string length and alphabet assertions replace the regex. |
| domain/principal/ApiTokenMintTest.kt | parse round-trips the id and a secret whose SHA-256 is the stored hash | `api_token_minter::tests::parse_round_trips_the_id_and_a_secret_whose_sha_256_is_the_stored_hash` | Resolves the deferred adapter row in domain/principal.md using the real CSPRNG and hasher. |
| domain/principal/ApiTokenMintTest.kt | two mints differ (SecureRandom) | `api_token_minter::tests::two_mints_differ_secure_random` | Resolves the deferred adapter row in domain/principal.md using the OS CSPRNG. |
| domain/principal/ApiTokenMintTest.kt | structurally invalid bearers parse to null, not thrown | not applicable | Already ported in domain `api_token::tests::structurally_invalid_bearers_parse_to_null_not_thrown`; no minter called. |
| domain/principal/ApiTokenMintTest.kt | the documented format is enforced: non-hex / overlong id, wrong secret length, oversized bearer reject | not applicable | Already ported in domain `api_token::tests::the_documented_format_is_enforced_non_hex_overlong_id_wrong_secret_length_oversized_bearer_reject`; no minter called. |
| domain/principal/ApiTokenMintTest.kt | a legit minted token (incl. a secret containing `_`) still parses to a 32-byte secret | not applicable | Already ported in domain `api_token::tests::a_legit_minted_token_incl_a_secret_containing_still_parses_to_a_32_byte_secret`; the input is a literal and no minter is called. |
| domain/service/SecretHygieneTest.kt | mint and authenticate never log the plaintext or the secret segment | `secret_hygiene::mint_and_authenticate_never_log_the_plaintext_or_the_secret_segment` (plainbase-store) | Ported over real SQLite with ApiTokenMinter, TokenHasher and shared tracing capture of messages and fields; the unchanged TRACE probe proves capture is enabled. Boolean Agent/Anonymous assertions verify successful, wrong-secret and unknown-id authentication. Deliberate divergence: deterministic injected minter bytes, whole-secret extraction at the first boundary after `pb_`, and five independent literal format rows alongside the one mint/auth secrecy case. Restoring the old extraction fails the secrecy assertion before the shape guards. See `ledger/store/sqldelight.md`. |
| nativeTest/frameworks/ktor/TokenAntiEnumerationTest.kt | unknown-id and wrong-secret are HTTP-indistinguishable and both run the compare once | `token_anti_enumeration::unknown_id_and_wrong_secret_are_http_indistinguishable_and_both_run_the_compare_once` | Loopback fixture requests use the real HTTP extractor, SQLite repository and token hasher. The two response statuses and body bytes match, with verifier counts of one after the unknown ID and two after the wrong secret. |
| nativeTest/frameworks/cli/MintTokenCommandNativeTest.kt | admin mint-token prints a recoverable token whose plaintext is never persisted | plainbase-testkit `mint_token_command_native::admin_mint_token_prints_a_recoverable_token_whose_plaintext_is_never_persisted` | `admin mint-token ci-bot` exits 0 and prints a `pb_` token in the expected ASCII format. The printed token authenticates as Agent against the reopened database, whose one row exposes a 32-byte hash distinct from the token bytes. |
| frameworks/cli/SetupTokenCommandTest.kt | setup-token mints on an empty builtin DB and the printed token consumes successfully | plainbase-testkit `setup_token_command::setup_token_mints_on_an_empty_builtin_db_and_the_printed_token_consumes_successfully` | The printed token can be consumed through a fresh service over the reopened application database using `alice` and `pw`. |

The other service, route, policy and repository tests that construct these adapters use them as fixture providers
for their own subjects. Their ledger rows remain with those subjects. Adapter availability is reconciled with the domain and store ledgers.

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
- `default_minters::public_hasher_only_constructors_mint_valid_distinct_tokens`: external-crate integration test
  covers all three fixture kinds with public `with_hasher(TokenHasher)` constructors and the default OS random
  source; API secret/hash round trip, session/setup string hashes, independent CSRF draws and fresh tokens.
  Before the constructors were added all three calls failed with E0599 (exit 101). Existing injectable `new`
  constructors remain available and `Default` delegates to `with_hasher`.
- `argon2_zeroize::argon2_memory_wiping_feature_is_enabled`: compiles and executes a `Block::zeroize` call on a
  nonzero block. Already fixed before this task: the crate's existing argon2 workspace dependency explicitly enables
  `zeroize`, confirmed by `cargo tree -e features -i argon2`. The pinned 0.6.0 source clears H0 and both final-block
  hash buffers under that feature. No Cargo.toml or Cargo.lock change, so no fetch or lockfile diff was needed.

OS random-source exhaustion is not induced; injected failing sources stand in for it. A failure is returned as a
`CredentialError` rather than issuing a credential. Kotlin SecureRandom provider exceptions and their exact messages
are JVM-specific and are not reproduced. No timing claim is based on wall-clock measurements.

Validation mutation: removed `TOKEN_PREFIX` from the API mint's formatting expression. The focused
`fixed_random_bytes_match_jvm_token_text_hash_and_csrf` test failed (exit 101) on the first Kotlin vector's plaintext,
with `0001020304050607_...` rather than `pb_0001020304050607_...`. Restored the expression by editing.

# Ledger: security/security

One row per Kotlin test exercising this job. Names are verbatim; Rust names drop punctuation.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | hash then verify round-trips | `argon2_password_hasher::tests::hash_then_verify_round_trips` | ported, same password and 8192 KiB/one-pass parameters |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | wrong password is rejected | `argon2_password_hasher::tests::wrong_password_is_rejected` | ported, same input |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | same password hashes to different encodings (salted) | `argon2_password_hasher::tests::same_password_hashes_to_different_encodings_salted` | ported, two real CSPRNG salts |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | hashing zeroes nothing in the caller's CharArray but still verifies a copy | `argon2_password_hasher::tests::hashing_zeroes_nothing_in_the_callers_char_array_but_still_verifies_a_copy` | ported, same input and caller clearing; also asserts caller unchanged |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | wrong-version hash is rejected | `argon2_password_hasher::tests::wrong_version_hash_is_rejected` | ported, v=16 mutation |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | missing or malformed version segment is rejected | `argon2_password_hasher::tests::missing_or_malformed_version_segment_is_rejected` | ported, same three replacements |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | tampered hash segment is rejected | `argon2_password_hasher::tests::tampered_hash_segment_is_rejected` | ported, first digest character flipped |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | tampered salt segment is rejected | `argon2_password_hasher::tests::tampered_salt_segment_is_rejected` | ported, first salt character flipped |
| nativeTest/frameworks/security/Argon2PasswordHasherTest.kt | structurally invalid encodings are rejected, not thrown | `argon2_password_hasher::tests::structurally_invalid_encodings_are_rejected_not_thrown` | ported, same ten malformed strings |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for wrong algorithm | `argon2_password_hasher::tests::should_return_false_without_throwing_for_wrong_algorithm` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for wrong version | `argon2_password_hasher::tests::should_return_false_without_throwing_for_wrong_version` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for missing version prefix | `argon2_password_hasher::tests::should_return_false_without_throwing_for_missing_version_prefix` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for missing memory parameter | `argon2_password_hasher::tests::should_return_false_without_throwing_for_missing_memory_parameter` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for missing iteration parameter | `argon2_password_hasher::tests::should_return_false_without_throwing_for_missing_iteration_parameter` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for missing parallelism parameter | `argon2_password_hasher::tests::should_return_false_without_throwing_for_missing_parallelism_parameter` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for nonnumeric parameter | `argon2_password_hasher::tests::should_return_false_without_throwing_for_nonnumeric_parameter` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for zero parameter | `argon2_password_hasher::tests::should_return_false_without_throwing_for_zero_parameter` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for negative parameter | `argon2_password_hasher::tests::should_return_false_without_throwing_for_negative_parameter` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for overflowed parameter | `argon2_password_hasher::tests::should_return_false_without_throwing_for_overflowed_parameter` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for memory above the verification cap | `argon2_password_hasher::tests::should_return_false_without_throwing_for_memory_above_the_verification_cap` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for iterations above the verification cap | `argon2_password_hasher::tests::should_return_false_without_throwing_for_iterations_above_the_verification_cap` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for parallelism above the verification cap | `argon2_password_hasher::tests::should_return_false_without_throwing_for_parallelism_above_the_verification_cap` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for insufficient memory per lane | `argon2_password_hasher::tests::should_return_false_without_throwing_for_insufficient_memory_per_lane` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for invalid salt base64 | `argon2_password_hasher::tests::should_return_false_without_throwing_for_invalid_salt_base64` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for invalid hash base64 | `argon2_password_hasher::tests::should_return_false_without_throwing_for_invalid_hash_base64` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for empty salt | `argon2_password_hasher::tests::should_return_false_without_throwing_for_empty_salt` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for empty hash | `argon2_password_hasher::tests::should_return_false_without_throwing_for_empty_hash` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for salt shorter than 8 bytes | `argon2_password_hasher::tests::should_return_false_without_throwing_for_salt_shorter_than_8_bytes` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for hash shorter than 4 bytes | `argon2_password_hasher::tests::should_return_false_without_throwing_for_hash_shorter_than_4_bytes` | ported, same string |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for salt longer than 64 bytes | `argon2_password_hasher::tests::should_return_false_without_throwing_for_salt_longer_than_64_bytes` | ported, same 87-character salt |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for hash longer than 64 bytes | `argon2_password_hasher::tests::should_return_false_without_throwing_for_hash_longer_than_64_bytes` | ported, same 87-character hash |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should return false without throwing for PHC string longer than 512 characters | `argon2_password_hasher::tests::should_return_false_without_throwing_for_phc_string_longer_than_512_characters` | ported, same 513-character salt |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should reject a duplicate parameter | `argon2_password_hasher::tests::should_reject_a_duplicate_parameter` | ported, appends m=256 to a real PHC |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should reject an unknown parameter | `argon2_password_hasher::tests::should_reject_an_unknown_parameter` | ported, appends x=1 to a real PHC |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should accept the required parameters in a different order | `argon2_password_hasher::tests::should_accept_the_required_parameters_in_a_different_order` | ported, same p,t,m order |
| frameworks/security/Argon2PasswordHasherMalformedPhcTest.kt | should reject constructor settings that the verifier would refuse | `argon2_password_hasher::tests::should_reject_constructor_settings_that_the_verifier_would_refuse` | ported, same six settings |
| frameworks/security/ProxyCsrfTest.kt | an issued token validates against itself (cookie == header, HMAC re-derives) | `proxy_csrf::tests::an_issued_token_validates_against_itself_cookie_header_hmac_re_derives` | ported, key bytes 0..31 |
| frameworks/security/ProxyCsrfTest.kt | cookie ≠ header → false (double-submit equality) | `proxy_csrf::tests::cookie_header_false_double_submit_equality` | ported, two fresh tokens |
| frameworks/security/ProxyCsrfTest.kt | a missing cookie OR a missing header → false | `proxy_csrf::tests::a_missing_cookie_or_a_missing_header_false` | ported, all three absent-side combinations |
| frameworks/security/ProxyCsrfTest.kt | a blank cookie/header → false | `proxy_csrf::tests::a_blank_cookie_header_false` | ported, same blank inputs |
| frameworks/security/ProxyCsrfTest.kt | a malformed-base64 value → false, never an unhandled exception (MINOR fold-in) | `proxy_csrf::tests::a_malformed_base64_value_false_never_an_unhandled_exception_minor_fold_in` | ported, same invalid string and AAAA short decode |
| frameworks/security/ProxyCsrfTest.kt | a tampered token (flipped nonce char) → false (HMAC tail no longer re-derives) | `proxy_csrf::tests::a_tampered_token_flipped_nonce_char_false_hmac_tail_no_longer_re_derives` | ported, same first-character flip |
| frameworks/security/ProxyCsrfTest.kt | a token issued under key A fails under key B (unforgeable without the server key) | `proxy_csrf::tests::a_token_issued_under_key_a_fails_under_key_b_unforgeable_without_the_server_key` | ported, same two keys |
| frameworks/ktor/ProxyCsrfRouteTest.kt | a proxy-Human GET /session issues a token + a pb_proxy_csrf cookie; auth_mode=proxy, authenticated=true | `proxy_csrf_route::a_proxy_human_get_session_issues_a_token_a_pb_proxy_csrf_cookie_auth_mode_proxy_authenticated_true` | Enforced proxy mode returns 200 with authenticated true, mode proxy, username bob and a nonblank CSRF token. The matching mutation case exercises the cookie. |
| frameworks/ktor/ProxyCsrfRouteTest.kt | a proxy-Human mutation with the matching double-submit passes CSRF | `proxy_csrf_route::a_proxy_human_mutation_with_the_matching_double_submit_passes_csrf` | The same cookie client echoes the session token in the header, and the read-only token mint returns 201. |
| frameworks/ktor/ProxyCsrfRouteTest.kt | a proxy-Human mutation WITHOUT an X-CSRF-Token → 403 csrf_failed | `proxy_csrf_route::a_proxy_human_mutation_without_an_x_csrf_token_403_csrf_failed` | A session cookie alone gives 403 with error code `csrf_failed`. |
| frameworks/ktor/ProxyCsrfRouteTest.kt | a proxy-Human mutation with a WRONG X-CSRF-Token → 403 | `proxy_csrf_route::a_proxy_human_mutation_with_a_wrong_x_csrf_token_403` | The issued cookie and original wrong header value give 403. |
| frameworks/ktor/ProxyCsrfRouteTest.kt | a cross-site forged mutation (no pb_proxy_csrf cookie to echo) → 403 | `proxy_csrf_route::a_cross_site_forged_mutation_no_pb_proxy_csrf_cookie_to_echo_403` | The fresh client submits a header proof issued by a separate harness over the same fixed key, without the cookie, and gets 403. |
| frameworks/ktor/ProxyCsrfRouteTest.kt | a pb_ bearer mutation in proxy mode is STILL CSRF-exempt (regression) | `proxy_csrf_route::a_pb_bearer_mutation_in_proxy_mode_is_still_csrf_exempt_regression` | The original seeded page and If-Match hash are used for a PUT with the commit-mode bearer and no CSRF token. The response status differs from 403. |
| RuntimeCompositionArchitectureTest.kt | ServingRuntime has one declaration, one scoped construction, and a concrete projection | `runtime_composition_architecture::serving_runtime_has_one_declaration_one_scoped_construction_and_a_concrete_projection` | The production scan forbids constructing `ProxyCsrf` with an inline byte array or vector. The guarded projection's security inputs and extraction are pinned in `ledger/cli/runtime.md`. |

DummyPasswordHash.kt has no dedicated Kotlin test. Its Rust-only test records exactly one hash of the fixed passphrase
and verifies a real dummy PHC with the supplied parameters. Service and route harnesses that merely construct these
adapters as fixtures for other subjects are not crypto test ports. This includes KoinResourceInstallerTest's
"effectful ProxyCsrf admission waits for held app_meta work before service drain", which tests admission/draining.

Rust-only controls (inline goldens are generated from the actual Kotlin classes using Kotlin 2.4.20 and Bouncy Castle
1.86, compiled directly with K2JVMCompiler, without Gradle):

- `kotlin_known_answers_verify_and_rust_emits_the_same_phc`: empty, ASCII, non-ASCII/supplementary, unpaired UTF-16
  surrogates and embedded NUL passwords; deterministic salt bytes 0..15. Tests both verification and exact Rust emission.
- `kotlin_known_answers_cover_lanes_memory_rounding_and_output_bounds`: minimum salt/hash, four lanes, a nonmultiple
  memory cost, two passes and maximum salt/hash sizes. Verifies with a differently configured hasher.
- `phc_accepts_complete_padding_but_rejects_partial_padding_and_trailing_bits`: optional complete padding, partial and
  excessive padding, invalid trailing bits, alphabets and whitespace. The selected engines reject Kotlin's AQ= case.
- `phc_matches_kotlin_prefix_unicode_numbers_and_utf16_length_limit`: unchecked prefix, literal v=, signed/Unicode
  numeric parameters, malformed parameter syntax and exact UTF-16 length boundary.
- `constructor_errors_preserve_kotlin_messages_and_validation_order`: error text, check order and default parameters.
- `phc_resource_envelope_is_checked_before_computation`: directly checks the production parser's refusal of out-of-range
  work factors and decode lengths, since verifying an unrelated digest would return false even after expensive work.
- `deterministic_issue_matches_kotlin_hmac_and_base64url_golden`: Kotlin CSRF HMAC/encoding golden and decode policy.
- `validation_rejects_changed_mac_and_every_wrong_decoded_length`: digest tampering, lengths on either side of 48,
  and fresh nonces.
- `decoder_preserves_kotlin_blank_alphabet_padding_and_trailing_bits_rules`: URL-safe ABSENT decoding and blank input.
- `empty_key_is_rejected_at_construction` asserts `ProxyCsrfError` with "Empty key" from `ProxyCsrf::new` given an empty key.

The native Kotlin test's GraalVM reflection rationale is platform-specific. Rust executes the same hashing assertions
directly; it does not reproduce the JVM closed-world provider machinery. SecureRandom's entropy stream is not copied;
the default Rust generators use the OS CSPRNG, and injected fixed bytes pin the wire formats.

Mutation evidence: changing the padded-engine selection from `contains('=')` to `ends_with("===")` refused the
complete padding Kotlin accepts. `phc_accepts_complete_padding_but_rejects_partial_padding_and_trailing_bits` failed
at `assert!(hasher.verify(&plain, &padded))` (one failed, 52 filtered out). Restored by editing the condition back.

Reverse check: the Rust hasher wrote 28 PHCs to an oracle input (the seven inline golden vectors, each in original,
fully padded, malformed-version and noncanonical trailing-bit forms). The compiled Kotlin hasher matched all 28
expected verification results, including non-ASCII, unpaired surrogates and NUL passwords.

## Credential primitive failures

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | | `argon2_password_hasher::tests::hash_returns_the_random_source_failure` | A failing injected random source makes `hash` return its `CredentialError` instead of a PHC. Restoring the old `expect` at the salt draw panicked with `secure randomness unavailable: Random("injected")` (edited back). |
| none (Rust-only) | | `argon2_password_hasher::tests::argon2_allocation_and_password_length_failures_become_password_hash_errors` | Drives the helper that maps `argon2::Error`, with `OutOfMemory` and `PwdTooLong` constructed directly so no test allocates gigabytes; both become `CredentialError::PasswordHash` carrying argon2's text. `hash` and `verify` route every computation error through it, so a failed verify is an error, never a rejected password. The over-4 GiB password case stays unreachable over HTTP only once the auth routes port Kotlin's 64 KiB auth body cap. Restoring the old `expect` inside the helper panicked with `validated Argon2 inputs: OutOfMemory` (edited back). |
| none (Rust-only) | | `proxy_csrf::tests::issue_returns_the_random_source_failure` | A failing injected random source makes `issue` return its `CredentialError` instead of a token. Restoring the old `expect` at the nonce draw panicked with `secure randomness unavailable: Random("injected")` (edited back). |
| none (Rust-only) | | `api_token_minter::tests::a_failing_random_source_fails_every_minter` | One failing injected source makes the API, session and setup minters each return its `CredentialError` instead of a token. Restoring the old `expect` at each minter's first draw, one minter at a time, panicked inside that minter (edited back). |

In Kotlin, a failure issuing the proxy CSRF token in `SessionRoutes.kt:33` reaches the server's
`exception<Throwable>` handler in `KtorServer.kt:605`, which returns HTTP 500. A failure computing the dummy
password hash in `RestModule.kt:120` prevents Koin from constructing the login service.

## Credential primitive failures, review additions

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | Random source failing on the second draw | `api_token_minter::tests::api_and_session_minters_return_a_second_draw_failure` | A source that fills the first buffer and fails on the next call makes the API minter and the session minter each return that failure instead of a token, so neither second draw (the API secret, the session CSRF value) can be skipped. |
| none (Rust-only) | Oversized password copy | `argon2_password_hasher::tests::password_buffer_refuses_lengths_that_exceed_capacity` | A password length whose UTF-8 copy size overflows, or exceeds what a vector can hold, returns the password hash error instead of panicking; neither case allocates. |
