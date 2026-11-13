# Ledger: objectstore/objectstore

One row per Kotlin test that exercises this package's files. Kotlin test names are verbatim. `S3WireKeyTreePathTest.kt`
and `SigV4SignerNativeTest.kt` are under `server/src/nativeTest/kotlin/com/plainbase/frameworks/objectstore/`; the
others are under `server/src/test/kotlin/com/plainbase/frameworks/objectstore/`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| S3WireKeyTest.kt | decodes a whole key whose separators and hostile bytes are percent-encoded (%2F -> '/') | `s3_wire_key::tests::decodes_a_whole_key_whose_separators_and_hostile_bytes_are_percent_encoded_2f` | ported, same input and result |
| S3WireKeyTest.kt | a literal '+' stays '+', never a space (S3 emits %20, never '+') | `s3_wire_key::tests::a_literal_stays_never_a_space_s3_emits_20_never` | ported, same input and result |
| S3WireKeyTest.kt | a percent-encoded multibyte UTF-8 sequence round-trips | `s3_wire_key::tests::a_percent_encoded_multibyte_utf_8_sequence_round_trips` | ported, same input and result |
| S3WireKeyTest.kt | an unescaped key with no percent-escapes is returned verbatim | `s3_wire_key::tests::an_unescaped_key_with_no_percent_escapes_is_returned_verbatim` | ported, same input and result |
| S3WireKeyTest.kt | a malformed escape refuses with ObjectStoreException (a malformed LIST response) | `s3_wire_key::tests::a_malformed_escape_refuses_with_object_store_exception_a_malformed_list_response` | ported, capability error returned instead of thrown |
| S3WireKeyTest.kt | a lone non-UTF-8 escape refuses (strict UTF-8, never U+FFFD) | `s3_wire_key::tests::a_lone_non_utf_8_escape_refuses_strict_utf_8_never_u_fffd` | ported, same invalid bytes |
| S3WireKeyTreePathTest.kt | an encoded slash and a space decode to the raw path and parse as a valid TreePath | deferred | needs unported MirrorKeyFunnel and IgnoreRules; do not replace the real funnel with a reproduction |
| S3WireKeyTreePathTest.kt | the SP1 hostile-key corpus (ampersand, dollar, plus, UTF-8 percent-bytes) decodes and parses | deferred | needs unported MirrorKeyFunnel and IgnoreRules |
| S3WireKeyTreePathTest.kt | never a plus-for-space - a literal plus decodes to a literal plus, never a space | `s3_wire_key::tests::never_a_plus_for_space_a_literal_plus_decodes_to_a_literal_plus_never_a_space` | ported, only the decoder is needed |
| S3WireKeyTreePathTest.kt | an NFD-named key decodes raw, then TreePath NFC-normalizes it (P4 raw-name preservation upstream) | deferred | asserts the real MirrorKeyFunnel result; funnel and IgnoreRules are unported |
| S3WireKeyTreePathTest.kt | a dot-prefixed segment is ineligible - skipped by the funnel, never admitted | deferred | needs unported MirrorKeyFunnel and IgnoreRules |
| S3WireKeyTreePathTest.kt | a key that does not parse as a valid TreePath (traversal, empty segment) is ineligible | deferred | needs unported MirrorKeyFunnel and IgnoreRules |
| S3WireKeyTreePathTest.kt | a sandbox-escape key (backslash, drive-letter, traversal) is rejected on ANY platform | deferred | needs unported MirrorKeyFunnel escapesRoot and eligible methods |
| S3WireKeyTreePathTest.kt | a malformed percent-escape throws ObjectStoreException rather than admitting a guess | `s3_wire_key::tests::a_malformed_percent_escape_throws_object_store_exception_rather_than_admitting_a_guess` | ported, only the decoder is needed |
| SigV4SignerNativeTest.kt | published GET object vector - signature, canonical request, and string to sign | `sig_v4_signer::tests::published_get_object_vector_signature_canonical_request_and_string_to_sign` | ported, same AWS values and all four artifact assertions |
| SigV4SignerNativeTest.kt | published PUT object vector - non-empty payload hash and a percent-encoded key | `sig_v4_signer::tests::published_put_object_vector_non_empty_payload_hash_and_a_percent_encoded_key` | ported, same AWS values |
| SigV4SignerNativeTest.kt | published GET lifecycle vector - a query parameter with an empty value | `sig_v4_signer::tests::published_get_lifecycle_vector_a_query_parameter_with_an_empty_value` | ported, same AWS values |
| SigV4SignerNativeTest.kt | published list objects vector - query pairs sort by encoded key | `sig_v4_signer::tests::published_list_objects_vector_query_pairs_sort_by_encoded_key` | ported, same unsorted input and AWS signature |
| SigV4SignerNativeTest.kt | header names lowercase and sort - values trim and collapse inner whitespace | `sig_v4_signer::tests::header_names_lowercase_and_sort_values_trim_and_collapse_inner_whitespace` | ported, same input and canonical lines |
| SigV4SignerNativeTest.kt | key encoding - unreserved kept, everything else UTF-8 percent-encoded uppercase, slashes preserved | `sig_v4_signer::tests::key_encoding_unreserved_kept_everything_else_utf_8_percent_encoded_uppercase_slashes_preserved` | ported, all five exact input/output pairs |
| SigV4SignerNativeTest.kt | query value encoding covers the continuation-token alphabet | `sig_v4_signer::tests::query_value_encoding_covers_the_continuation_token_alphabet` | ported, same input and canonical query |
| S3ObjectClientTest.kt | GET: path-style URL with an encoded key, signed wire bytes, bytes + etag through | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | GET and HEAD map 404 to null | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | HEAD returns the etag and the Content-Length the engine reports | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | successful object responses without an ETag fail closed | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | PUT If-None-Match:* sends the exclusive-create header and signs the payload | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | PUT signs the RAW content-type and sends it byte-for-byte (a normalizing ContentType would 403) | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | PUT If-Match sends the CAS etag; 412 and 409 both surface as PreconditionFailed with the raw code | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | unconditional byte-array and streamed PUTs throw on 409 or 412 instead of reporting a refused condition | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | DELETE succeeds on 204 and on 404 (idempotent), throws on anything else | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | LIST: v2 + encoding-type=url always, prefix and pagination params encoded and signed | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | a truncated GET (declared Content-Length, short body) REFUSES - never a silent short body | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | the exact-size path round-trips a declared-length body byte-for-byte (the common GET shape) | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | B1: a throttled GET (503, 503, 200) succeeds after two bounded backoffs | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | B2: a persistently throttled GET exhausts the bound and throws, every delay AND the total bounded | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | B3: a non-throttle 5xx does not retry - a misconfiguration must surface at once, not at triple the latency | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | B4: a 429 retries exactly like a 503 | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | C1: a body past the clamp grows to the declared size and round-trips byte-for-byte | deferred | D8 S3ObjectClient and channel harness unported |
| S3ObjectClientTest.kt | C2: a body of exactly the clamp round-trips with no growth at all | deferred | D8 S3ObjectClient and channel harness unported |
| S3ObjectClientTest.kt | C3: a short body past the clamp still REFUSES - the clamp must not reopen the silent-truncation hole | deferred | D8 S3ObjectClient and channel harness unported |
| S3ObjectClientTest.kt | C4: the initial capacity is clamped, and a small declared length is left alone | deferred | D8 S3ObjectClient unported |
| S3ObjectClientTest.kt | HEAD on a 2xx with no Content-Length fails closed, never a silent zero-size (M5) | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | GET and LIST refuse a response body over the configured cap (M2) | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | get with an unbounded maxBytes override bypasses the response cap (the override exists for completeness/tests) | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | getToFile STREAMS the body to a file uncapped (B-C3): a body over the response cap still lands; a 404 returns false | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | putFromFile STREAMS the file body over the wire and stream-hashes it for SigV4 (signed == wire, B-C3) | deferred | D8 S3ObjectClient and HTTP harness unported; Rust-only file-hash test covers multiple chunks, not signed wire bytes |
| S3ObjectClientTest.kt | deriveMaxResponseBytes: default floor wins for small assets, a raised asset cap lifts it, overflow saturates (R2-4/R3-1) | deferred | D8 S3ObjectClient unported |
| S3ObjectClientTest.kt | an unexpected status surfaces as ObjectStoreException with the status and body | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | an oversized hostile error body stays bounded while preserving the status and useful prefix | deferred | D8 S3ObjectClient and HTTP harness unported |
| S3ObjectClientTest.kt | a case-variant of an engine-managed header name refuses at the signing seam | deferred | D8 S3ObjectClient signedRequest seam unported |
| S3ObjectClientTest.kt | virtual-host addressing: bucket prefixes the host, drops out of the path, and is the signed host | deferred | D8 S3ObjectClient signedRequest seam unported |
