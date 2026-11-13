# Ledger: store/security

Kotlin names below replace an em dash with a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/security/ServerKeyStoreTest.kt | first load generates + persists; a second load over the same db returns the SAME key (restart-stable) | `server_key_store::tests::first_load_generates_persists_a_second_load_over_the_same_db_returns_the_same_key_restart_stable` | Ported with an in-memory AppDb and the system CSPRNG. |
| frameworks/security/ServerKeyStoreTest.kt | the stored app_meta value is base64url of 32 random bytes: not the raw key, and distinct across DBs | `server_key_store::tests::the_stored_app_meta_value_is_base64url_of_32_random_bytes_not_the_raw_key_and_distinct_across_dbs` | Ported over two fresh in-memory databases. |

No assigned Kotlin tests are deferred or not applicable. Fixture-only uses excluded: NativeRestWiring builds the key
for ProxyAuthNativeTest and AuthDtoContentNegotiationNativeTest, whose subject is proxy authentication and CSRF over
routes, and KoinResourceInstallerTest reaches it through RestModule to test lifecycle draining.

Rust-only checks:

- `a_padded_stored_key_is_regenerated`: the required regression; switching the decoder to accept padding fails it.
- `stored_key_acceptance_and_fail_forward_match_kotlin`: eight counted data-file cases, with the outcome column
  verified using Kotlin stdlib 2.4.20 by `Base64Oracle.java` beside the corpus. Covers canonical reuse, padding,
  nonzero trailing bits, wrong length, illegal/foreign symbols, whitespace and empty text.
- `a_blob_stored_key_is_decoded_like_xerial_get_string`: wrong storage class still reuses the valid key.
- `key_survives_reopening_the_database_without_randomness`: a real schema-18 file is reopened through a new AppDb.
- `read_random_and_persistence_errors_escape_instead_of_regenerating`: the decode-only catch must not hide other errors.
