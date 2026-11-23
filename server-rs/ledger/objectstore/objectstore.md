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
| S3WireKeyTreePathTest.kt | an encoded slash and a space decode to the raw path and parse as a valid TreePath | `mirror_key_funnel::tests::an_encoded_slash_and_a_space_decode_to_the_raw_path_and_parse_as_a_valid_tree_path` | ported, same encoded key, decoded bytes and real funnel result |
| S3WireKeyTreePathTest.kt | the SP1 hostile-key corpus (ampersand, dollar, plus, UTF-8 percent-bytes) decodes and parses | `mirror_key_funnel::tests::the_sp1_hostile_key_corpus_ampersand_dollar_plus_utf_8_percent_bytes_decodes_and_parses` | ported, same four input/output pairs through the real funnel |
| S3WireKeyTreePathTest.kt | never a plus-for-space - a literal plus decodes to a literal plus, never a space | `s3_wire_key::tests::never_a_plus_for_space_a_literal_plus_decodes_to_a_literal_plus_never_a_space` | ported, only the decoder is needed |
| S3WireKeyTreePathTest.kt | an NFD-named key decodes raw, then TreePath NFC-normalizes it (P4 raw-name preservation upstream) | `mirror_key_funnel::tests::an_nfd_named_key_decodes_raw_then_tree_path_nfc_normalizes_it_p4_raw_name_preservation_upstream` | ported, same NFD input retained upstream and NFC result |
| S3WireKeyTreePathTest.kt | a dot-prefixed segment is ineligible - skipped by the funnel, never admitted | `mirror_key_funnel::tests::a_dot_prefixed_segment_is_ineligible_skipped_by_the_funnel_never_admitted` | ported, same three inputs through IgnoreRules |
| S3WireKeyTreePathTest.kt | a key that does not parse as a valid TreePath (traversal, empty segment) is ineligible | `mirror_key_funnel::tests::a_key_that_does_not_parse_as_a_valid_tree_path_traversal_empty_segment_is_ineligible` | ported, same three inputs |
| S3WireKeyTreePathTest.kt | a sandbox-escape key (backslash, drive-letter, traversal) is rejected on ANY platform | `mirror_key_funnel::tests::a_sandbox_escape_key_backslash_drive_letter_traversal_is_rejected_on_any_platform` | ported, same four hostile keys and legitimate control, both guard and funnel asserted |
| S3WireKeyTreePathTest.kt | a malformed percent-escape throws ObjectStoreException rather than admitting a guess | `s3_wire_key::tests::a_malformed_percent_escape_throws_object_store_exception_rather_than_admitting_a_guess` | ported, only the decoder is needed |
| SigV4SignerNativeTest.kt | published GET object vector - signature, canonical request, and string to sign | `sig_v4_signer::tests::published_get_object_vector_signature_canonical_request_and_string_to_sign` | ported, same AWS values and all four artifact assertions |
| SigV4SignerNativeTest.kt | published PUT object vector - non-empty payload hash and a percent-encoded key | `sig_v4_signer::tests::published_put_object_vector_non_empty_payload_hash_and_a_percent_encoded_key` | ported, same AWS values |
| SigV4SignerNativeTest.kt | published GET lifecycle vector - a query parameter with an empty value | `sig_v4_signer::tests::published_get_lifecycle_vector_a_query_parameter_with_an_empty_value` | ported, same AWS values |
| SigV4SignerNativeTest.kt | published list objects vector - query pairs sort by encoded key | `sig_v4_signer::tests::published_list_objects_vector_query_pairs_sort_by_encoded_key` | ported, same unsorted input and AWS signature |
| SigV4SignerNativeTest.kt | header names lowercase and sort - values trim and collapse inner whitespace | `sig_v4_signer::tests::header_names_lowercase_and_sort_values_trim_and_collapse_inner_whitespace` | ported, same input and canonical lines |
| SigV4SignerNativeTest.kt | key encoding - unreserved kept, everything else UTF-8 percent-encoded uppercase, slashes preserved | `sig_v4_signer::tests::key_encoding_unreserved_kept_everything_else_utf_8_percent_encoded_uppercase_slashes_preserved` | ported, all five exact input/output pairs |
| SigV4SignerNativeTest.kt | query value encoding covers the continuation-token alphabet | `sig_v4_signer::tests::query_value_encoding_covers_the_continuation_token_alphabet` | ported, same input and canonical query |
| S3ObjectClientTest.kt | GET: path-style URL with an encoded key, signed wire bytes, bytes + etag through | `s3_object_client::tests::get_path_style_url_with_an_encoded_key_signed_wire_bytes_bytes_etag_through` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | GET and HEAD map 404 to null | `s3_object_client::tests::get_and_head_map_404_to_null` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | HEAD returns the etag and the Content-Length the engine reports | `s3_object_client::tests::head_returns_the_etag_and_the_content_length_the_engine_reports` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | successful object responses without an ETag fail closed | `s3_object_client::tests::successful_object_responses_without_an_etag_fail_closed` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | PUT If-None-Match:* sends the exclusive-create header and signs the payload | `s3_object_client::tests::put_if_none_match_sends_the_exclusive_create_header_and_signs_the_payload` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | PUT signs the RAW content-type and sends it byte-for-byte (a normalizing ContentType would 403) | `s3_object_client::tests::put_signs_the_raw_content_type_and_sends_it_byte_for_byte_a_normalizing_content_type_would_403` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | PUT If-Match sends the CAS etag; 412 and 409 both surface as PreconditionFailed with the raw code | `s3_object_client::tests::put_if_match_sends_the_cas_etag_412_and_409_both_surface_as_precondition_failed_with_the_raw_code` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | unconditional byte-array and streamed PUTs throw on 409 or 412 instead of reporting a refused condition | `s3_object_client::tests::unconditional_byte_array_and_streamed_puts_throw_on_409_or_412_instead_of_reporting_a_refused_condition` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | DELETE succeeds on 204 and on 404 (idempotent), throws on anything else | `s3_object_client::tests::delete_succeeds_on_204_and_on_404_idempotent_throws_on_anything_else` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | LIST: v2 + encoding-type=url always, prefix and pagination params encoded and signed | `s3_object_client::tests::list_v2_encoding_type_url_always_prefix_and_pagination_params_encoded_and_signed` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | a truncated GET (declared Content-Length, short body) REFUSES - never a silent short body | `s3_object_client::tests::a_truncated_get_declared_content_length_short_body_refuses_never_a_silent_short_body` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | the exact-size path round-trips a declared-length body byte-for-byte (the common GET shape) | `s3_object_client::tests::the_exact_size_path_round_trips_a_declared_length_body_byte_for_byte_the_common_get_shape` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | B1: a throttled GET (503, 503, 200) succeeds after two bounded backoffs | `s3_object_client::tests::b1_a_throttled_get_503_503_200_succeeds_after_two_bounded_backoffs` | ported, same status sequence, key, response and ETag; three requests, two injected sleeps in 200-300 and 400-600 ms; every request signature recomputed |
| S3ObjectClientTest.kt | B2: a persistently throttled GET exhausts the bound and throws, every delay AND the total bounded | `s3_object_client::tests::b2_a_persistently_throttled_get_exhausts_the_bound_and_throws_every_delay_and_the_total_bounded` | ported, same 503 body and key; four requests, three injected jitter windows, sum at most 2100 ms; 30-second cancellation watchdog bounds an unbounded retry regression |
| S3ObjectClientTest.kt | B3: a non-throttle 5xx does not retry - a misconfiguration must surface at once, not at triple the latency | `s3_object_client::tests::b3_a_non_throttle_5xx_does_not_retry_a_misconfiguration_must_surface_at_once_not_at_triple_the_latency` | ported, same 500 body and key; one request and no sleep, preserving ClientError::Status |
| S3ObjectClientTest.kt | B4: a 429 retries exactly like a 503 | `s3_object_client::tests::b4_a_429_retries_exactly_like_a_503` | ported, same status sequence, key, response and ETag; two requests and one injected sleep, additionally checks its 200-300 ms window |
| S3ObjectClientTest.kt | C1: a body past the clamp grows to the declared size and round-trips byte-for-byte | `s3_object_client::tests::c1_a_body_past_the_clamp_grows_to_the_declared_size_and_round_trips_byte_for_byte` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | C2: a body of exactly the clamp round-trips with no growth at all | `s3_object_client::tests::c2_a_body_of_exactly_the_clamp_round_trips_with_no_growth_at_all` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | C3: a short body past the clamp still REFUSES - the clamp must not reopen the silent-truncation hole | `s3_object_client::tests::c3_a_short_body_past_the_clamp_still_refuses_the_clamp_must_not_reopen_the_silent_truncation_hole` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | C4: the initial capacity is clamped, and a small declared length is left alone | `s3_object_client::tests::c4_the_initial_capacity_is_clamped_and_a_small_declared_length_is_left_alone` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | HEAD on a 2xx with no Content-Length fails closed, never a silent zero-size (M5) | `s3_object_client::tests::head_on_a_2xx_with_no_content_length_fails_closed_never_a_silent_zero_size_m5` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | GET and LIST refuse a response body over the configured cap (M2) | `s3_object_client::tests::get_and_list_refuse_a_response_body_over_the_configured_cap_m2` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | get with an unbounded maxBytes override bypasses the response cap (the override exists for completeness/tests) | `s3_object_client::tests::get_with_an_unbounded_max_bytes_override_bypasses_the_response_cap_the_override_exists_for_completeness_tests` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | getToFile STREAMS the body to a file uncapped (B-C3): a body over the response cap still lands; a 404 returns false | `s3_object_client::tests::get_to_file_streams_the_body_to_a_file_uncapped_b_c3_a_body_over_the_response_cap_still_lands_a_404_returns_false` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | putFromFile STREAMS the file body over the wire and stream-hashes it for SigV4 (signed == wire, B-C3) | `s3_object_client::tests::put_from_file_streams_the_file_body_over_the_wire_and_stream_hashes_it_for_sig_v4_signed_wire_b_c3` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | deriveMaxResponseBytes: default floor wins for small assets, a raised asset cap lifts it, overflow saturates (R2-4/R3-1) | `s3_object_client::tests::derive_max_response_bytes_default_floor_wins_for_small_assets_a_raised_asset_cap_lifts_it_overflow_saturates_r2_4_r3_1` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | an unexpected status surfaces as ObjectStoreException with the status and body | `s3_object_client::tests::an_unexpected_status_surfaces_as_object_store_exception_with_the_status_and_body` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | an oversized hostile error body stays bounded while preserving the status and useful prefix | `s3_object_client::tests::an_oversized_hostile_error_body_stays_bounded_while_preserving_the_status_and_useful_prefix` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | a case-variant of an engine-managed header name refuses at the signing seam | `s3_object_client::tests::a_case_variant_of_an_engine_managed_header_name_refuses_at_the_signing_seam` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| S3ObjectClientTest.kt | virtual-host addressing: bucket prefixes the host, drops out of the path, and is the signed host | `s3_object_client::tests::virtual_host_addressing_bucket_prefixes_the_host_drops_out_of_the_path_and_is_the_signed_host` | ported, original inputs and assertions using the loopback transport or direct body seam; ClientError preserves capability class |
| ListResponseParserTest.kt | golden: a one-page listing in the documented S3 shape | `list_response_parser::tests::golden_a_one_page_listing_in_the_documented_s3_shape` | ported, same XML and complete listing |
| ListResponseParserTest.kt | golden: a truncated page carries its continuation token | `list_response_parser::tests::golden_a_truncated_page_carries_its_continuation_token` | ported, same XML, key and token; also checks complete ETag and absent Size |
| ListResponseParserTest.kt | an empty listing has no contents and no token | `list_response_parser::tests::an_empty_listing_has_no_contents_and_no_token` | ported, same XML and listing |
| ListResponseParserTest.kt | entities and numeric character references decode in text nodes | `list_response_parser::tests::entities_and_numeric_character_references_decode_in_text_nodes` | ported, same XML and key |
| ListResponseParserTest.kt | a token inside a Contents block never masquerades as pagination state | `list_response_parser::tests::a_token_inside_a_contents_block_never_masquerades_as_pagination_state` | ported, same XML and absent top-level token |
| ListResponseParserTest.kt | <Size> is ADVISORY: a plain integer extracts, every other well-formed shape yields null, never a refusal | `list_response_parser::tests::size_is_advisory_a_plain_integer_extracts_every_other_well_formed_shape_yields_null_never_a_refusal` | ported, all ten original cases, same inputs and sizes |
| ListResponseParserTest.kt | a leading UTF-8 BOM is REFUSED, matching the StringReader DOM oracle (P2) | `list_response_parser::tests::a_leading_utf_8_bom_is_refused_matching_the_string_reader_dom_oracle_p2` | ported, same XML and refusal substring |
| ListResponseParserTest.kt | numeric character references are strict ASCII CharRefs; malformed forms refuse (P1) | `list_response_parser::tests::numeric_character_references_are_strict_ascii_char_refs_malformed_forms_refuse_p1` | ported, same eight refusals with the same `entity` substring, and the same AB plus CR accept |
| ListResponseParserTest.kt | literal CR / CRLF in accepted text is normalized to LF, matching the DOM parser (P3) | `list_response_parser::tests::literal_cr_crlf_in_accepted_text_is_normalized_to_lf_matching_the_dom_parser_p3` | ported, same XML and LF-normalized key/ETag; adds a literal CR beside an entity or character reference, which roxmltree alone leaves raw |
| ListResponseParserTest.kt | an untrusted value in a refusal message is truncated to a sane cap (M4) | `list_response_parser::tests::an_untrusted_value_in_a_refusal_message_is_truncated_to_a_sane_cap_m4` | ported, same 200-z entity input and `unknown entity` substring; the cap applies to the whole parser message rather than the entity name, so it asserts the 80-unit reason cap plus ellipsis and no 81-z run instead of an 80-z run |
| ListResponseParserTest.kt | valid XML declaration variants (single-quoted, with standalone) are accepted | `list_response_parser::tests::valid_xml_declaration_variants_single_quoted_with_standalone_are_accepted`; `list_response_parser::tests::an_xml_declaration_other_than_version_1_0_is_refused` | ported, all five original declarations; a version other than 1.0, which the Kotlin declaration grammar refused, still refuses with the `malformed XML declaration` substring |
| ListResponseParserTest.kt | a non-ASCII-named element refuses (the ASCII XML Name restriction, edition-independent) | `list_response_parser::tests::a_non_ascii_named_element_refuses_the_ascii_xml_name_restriction_edition_independent` | owner-approved real-parser deviation: same two inputs, 中bar now accepts, ªbar remains invalid under XML Name grammar; wording changes |
| ListResponseParserTest.kt | a Contents block with a dangling sibling tag is refused, not read as a bogus entry | `list_response_parser::tests::a_contents_block_with_a_dangling_sibling_tag_is_refused_not_read_as_a_bogus_entry` | ported, same malformed XML and `Bar` refusal substring |
| ListResponseParserTest.kt | refusals: everything outside the frozen shape throws, never guesses | `list_response_parser::tests::refusals_everything_outside_the_frozen_shape_throws_never_guesses`; `list_response_parser::tests::valid_xml_forms_are_accepted_by_the_real_parser` | all 24 original inputs retained: 19 refuse; comment, CDATA, PI, attributed Contents and self-closing empty token accept under the owner-approved parser deviation; the nine missing, duplicate, IsTruncated, pagination, unknown-entity and surrogate-reference refusals keep the Kotlin substring, while the ten DOCTYPE, malformed-declaration, unclosed-Contents, bare-ampersand and control-reference refusals carry parser wording |
| ListResponseParserOracleTest.kt | differential oracle (enumerated) - every accepted listing agrees with the JDK DOM parser | not applicable | replaced, as the plan entry directs, by the validator's JVM differential (Kotlin parser, Rust parser and the JDK DOM oracle over the fixtures plus a corpus that ports this generator); the JDK DOM oracle has no Rust counterpart |
| ListResponseParserOracleTest.kt | differential oracle (mutation) - a randomly corrupted well-formed listing never accepts what the oracle rejects | not applicable | replaced, as the plan entry directs, by the validator's JVM differential (Kotlin parser, Rust parser and the JDK DOM oracle over the fixtures plus a corpus that ports this mutation pass); the JDK DOM oracle has no Rust counterpart |

Frozen inputs and expected outputs are in `crates/plainbase-objectstore/tests/fixtures/list-response/cases.tsv`.
The 117 cases include the original goldens plus distinct Size, scope, pagination, XML grammar, line-ending, XML version,
scalar-reference and empty-prefix boundaries.
The scalar-reference check preserves Kotlin refusal where roxmltree substitutes U+FFFD for a surrogate or out-of-range reference.
Literal CR is normalized before parsing because roxmltree leaves a CR beside a reference raw. roxmltree never checks the
declared version, so the parser refuses any version other than 1.0, as Kotlin does: XML 1.1 rules would decode different text.
Beyond accepting valid XML, the real parser deviates in two directions. It refuses some XML that is not namespace-well-formed
and that Kotlin accepted: an unbound prefix, an empty prefix on an element tag (a matched `<:a>x</:a>`), a name with two
colons, misuse of the `xmlns` or `xml` prefix, and an attribute duplicated after namespace resolution. These always fail
closed, and S3 bodies use only the default namespace. The empty-prefix refusal is the parser's own check: roxmltree reads
`<:Contents>` as an unprefixed name and accepts it closed by `</Contents>`, which Kotlin and the DOM refuse, and the
listing would then silently omit that block. The real parser also accepts some malformed XML that Kotlin refused, with
no field value changing: an unchecked `standalone` value or a declaration attribute name that only begins with
`encoding`, a processing instruction with no space after its target or with a reserved `xml` target outside the
declaration, and a duplicate default `xmlns`. Names valid only under the fifth edition of XML 1.0, such as one
containing U+FEFF, are accepted as valid XML.
Rust strings cannot contain lone raw UTF-16 surrogates. Diagnostic caps retain complete scalars within 80 UTF-16 units,
so a boundary that Kotlin would split inside a surrogate pair ends one unit earlier in Rust.

## Asynchronous client port and private HTTP runtime

`ObjectStoreClient.kt`'s interface and `forEachListedObject` have no direct Kotlin tests: a search of both Kotlin test
trees found no call of the pagination helper. Two `ObjectBindingLatchTest` rows reach it indirectly, through the poll's
paginated bucket listing (`ObjectBucketLister.listBucket`), and are deferred below. The S3 implementation tests above
are recorded individually, with their completed implementation described below. No existing Kotlin test row is claimed
as ported by the transport tests below.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | relative redirect URL resolution | `object_io::tests::relative_redirects_match_the_ktor_oracle` | 16 Ktor 3.5.2 URLBuilder results, including literal dot segments, query-only and empty references; Java oracle and regeneration instructions beside the corpus |
| none (Rust-only) | same-authority redirect | `object_io::tests::same_authority_relative_redirect_keeps_the_original_signature_and_encoded_target` | exact encoded target, original Authorization/date/payload hash, one Host header; re-signing mutation made this test fail, then was removed by editing |
| none (Rust-only) | cross-authority redirect | `object_io::tests::cross_authority_redirect_removes_authorization_without_resigning_other_headers` | a second localhost port receives no Authorization, retains date and payload hash, and gets its own Host |
| none (Rust-only) | redirect authorization and downgrade oracle | `object_io::tests::redirect_authorization_matches_the_ktor_authority_oracle`; `object_io::tests::redirect_downgrades_match_the_ktor_authority_oracle` | 22 real Ktor 3.5.2 authority/decision rows in `authority.tsv`, with the extended Java oracle beside them; case-sensitive host/userinfo, each scheme's own default port, HTTP-to-HTTPS, and HTTPS-to-FTP; before the fix, the host-case and FTP rows failed; the authorization test reads Ktor's resolved next URL, not Rust's own Location resolution (see the userinfo note below) |
| none (Rust-only) | redirect port bounds and zero | `object_io::tests::redirect_ports_reject_out_of_range_values_before_authority_comparison`; `object_io::tests::redirect_zero_ports_use_the_scheme_default_and_omit_it_from_host_and_authority` | same-host 99999, IPv6 65536 and negative ports refuse before authority comparison; HTTP/HTTPS zero uses 80/443 with no Host or authority port; invalid Host and authority reads also refuse |
| none (Rust-only) | redirect methods, statuses and missing Location | `object_io::tests::only_get_and_head_follow_the_five_redirect_statuses_with_a_location` | 11 frozen wire cases, including HEAD 303, PUT, DELETE, 304, and absent Location |
| none (Rust-only) | redirect send limit | `object_io::tests::nineteen_redirect_hops_succeed_but_twenty_redirect_hops_refuse_after_twenty_sends` | 19 hops succeed after 20 sends; a 20th redirect refuses after exactly 20 sends |
| none (Rust-only) | HTTPS downgrade | `object_io::tests::https_to_http_redirect_is_returned_without_contacting_the_http_destination` | real trusted test-certificate HTTPS source, HTTP destination never contacted |
| none (Rust-only) | HTTPS-to-FTP downgrade | `object_io::tests::https_to_ftp_redirect_returns_the_original_status` | trusted HTTPS source returns its original 302 without attempting the FTP URL |
| none (Rust-only) | TLS and mid-exchange failures | `object_io::tests::untrusted_tls_is_ambiguous_and_no_transport_failure_is_retried` | untrusted TLS is typed and ambiguous; a dropped PUT connection receives one attempt |
| none (Rust-only) | definitive connect failure and error text | `object_io::tests::refused_connect_is_definitive_and_preserves_the_io_cause` | IO cause retained; TLS timeout and cancellation remain ambiguous; status message format pinned from a supplied reason phrase |
| none (Rust-only) | wire status reason phrases | `object_io::tests::custom_wire_status_phrase_is_preserved`; `object_io::tests::blank_wire_status_phrase_is_preserved`; `object_io::tests::canonical_wire_status_phrase_is_preserved` | real HTTP/1.1 503 responses preserve `Slow Down`, an empty phrase, and `Service Unavailable` through `ClientError::status`; custom and blank tests failed with the canonical phrase before the fix, while the canonical control passed |
| none (Rust-only) | object-store error conversion | `object_io::tests::object_store_conversion_retains_the_original_error_and_its_cause` | original ObjectStoreException and its nested IO cause survive conversion; display stays unchanged and the error remains ambiguous |
| none (Rust-only) | platform trust roots | `object_io::tests::invalid_platform_roots_are_skipped_but_an_empty_trust_store_refuses` | malformed roots before and after a valid certificate are skipped; empty and all-invalid stores fail; the code logs each skipped root at WARN, which the test does not capture |
| none (Rust-only) | whole-call deadline | `object_io::tests::redirects_and_response_consumption_share_one_deadline` | redirect chain cannot reset the deadline; response consumption remains inside it |
| none (Rust-only) | cancellation disposal | `object_io::tests::cancellation_drops_the_future_and_uncancelled_run_still_works` | explicit disposal, then an uncancelled operation on the same runtime |
| none (Rust-only) | pagination and asynchronous actions | `object_store_client::tests::pagination_visits_every_raw_entry_in_order_and_actions_can_await_more_operations` | raw keys and token bytes preserved in wire order, empty intermediate page continued, final unused token ignored, callback awaits DELETE through a trait object |
| none (Rust-only) | pagination failures | `object_store_client::tests::pagination_propagates_action_and_page_failures_without_fetching_another_page` | action and page errors propagate without another page/action |
| none (Rust-only) | concurrent bridge calls | `object_io_runtime::concurrent_os_threads_and_a_foreign_blocking_thread_can_drive_the_private_runtime` | four concurrent OS threads and another runtime's blocking thread; watchdog bounded |
| none (Rust-only) | private DNS blocking pool | `object_io_runtime::localhost_resolution_uses_the_private_pool_and_the_main_pool_control_trips_the_watchdog` | sole foreign blocking worker runs the localhost GET successfully; deliberately scheduling the exchange on the foreign runtime starves its DNS and trips the watchdog |
| none (Rust-only) | connect address ordering | `object_io::tests::ipv4_first_preserves_resolver_order_within_each_family` | interleaved IPv4/IPv6 addresses become IPv4 first, retaining resolver order within each family |
| none (Rust-only) | IPv6-only endpoint | `object_io_runtime::dual_family_localhost_connects_to_an_ipv6_only_listener` | localhost resolves to both families; the real HTTP exchange reaches a listener bound only on [::1]; this pins fallback across addresses, while the dual-listener test below pins the production ordering |
| none (Rust-only) | IPv4 wins when both families listen | `object_io_runtime::dual_family_localhost_prefers_the_ipv4_listener` | localhost resolves IPv6 then IPv4; listeners share one port on 127.0.0.1 and [::1]; exactly one IPv4 request and zero IPv6 requests. Removing the production sort failed with zero IPv4 requests (exit 101); restored sort passes |
| none (Rust-only) | redirect userinfo inheritance | `object_io::tests::redirect_userinfo_inheritance_matches_ktor_locations` | eight LocationOracle.java rows resolve absolute and scheme-relative references through the real resolver, then compare authorization decisions; omitted user/password fields inherit independently. Before the fix the first absolute reference lost user:pass (exit 101) |
| none (Rust-only) | stalled response body | `object_io_runtime::stalled_response_body_hits_the_socket_gap_bound_and_closes_the_socket` | response-body gap expires before the whole-call bound; peer observes socket close |
| none (Rust-only) | cancel in-flight request | `object_io_runtime::cancelling_a_stalled_exchange_closes_the_socket_and_a_later_run_still_succeeds` | stalled headers cancel promptly, peer observes close, later uncancelled GET succeeds |
| ObjectBindingLatchTest.kt | a create racing a paginated LIST is never reaped - the boundary is the rows BEFORE the first page | deferred | Requires the poll path (obj-watch) and ObjectAbsenceWorld (tests-object). The lister already captures the durable boundary before requesting any page. |
| ObjectBindingLatchTest.kt | an errored LIST page publishes NO generation and mints no proof - a partial manifest is not a smaller corpus | deferred | Requires the poll path (obj-watch) and ObjectAbsenceWorld (tests-object) to observe the proof and later convergence. The hydrate publication test covers preservation of the prior manifest on the same pagination failure. |
| none (Rust-only) | cache-miss CAS with saturated server blocking pool | deferred | Requires the ObjectContentStore CAS path (obj-cas). The transport-level success and must-hang control are executed above. |

Capability errors remain `ClientError`; they are not converted to a service-internal error. Kotlin's relevant catches
are the CAS/create catches in `ObjectContentStore`, its `isDefinitivePreSend` cause-chain check and `bootRefusal`, plus
`ObjectMirrorSupport`'s bundle ship/restore catches. These callers must retain the distinctions. No network error here
produces root unavailability. `From<hyper::Error>` preserves body/socket timeout classification for response readers.

Resolver failures and TCP failures are returned as `Connect` (both
prove zero request bytes sent); the separate `Dns` variant is available if a later connector distinguishes them.
Name resolution uses `tokio::net::lookup_host` only in the object store's private runtime, under its single item-level
Clippy exception. Addresses are tried sequentially, IPv4 first, retaining resolver order within each family. DNS and
all attempts share the existing connect bound. This matches the JVM's single IPv4-first address when it connects;
the recorded deviation is that later addresses, including an IPv6-only endpoint where the JVM failed, can connect.
Exact JDK/CIO/rustls cause wording is not reproduced. `ClientError::Status` carries the numeric code and reason phrase.
`ClientError::status` reads hyper 1.12's `hyper::ext::ReasonPhrase` response extension, falling back to the canonical
phrase only when the extension is absent. Display preserves the space after the code even for a blank phrase, as CIO
and Kotlin's unexpected-status message do. URLs must parse as HTTP URIs,
so malformed Location values with unescaped spaces or raw Unicode refuse rather than reproducing Ktor's broader
URLBuilder acceptance; a malformed port refuses with Ktor's own parser failure (see the port rule below).
GET and HEAD are bodyless in the object-store SPI; followed redirects replay the empty body. File streaming, body
caps, ETags and operation-level status mapping remain with the S3 client, which consumes the response inside `send`.

Ordering uses Vec for LIST entries and sequential awaited callbacks. URI path slicing finds ASCII separators in
already encoded paths and never exposes byte offsets as UTF-16 offsets. Relative references use the domain's JVM
whitespace helper; header names compare with ASCII case rules. Redirect authorization compares case-sensitive
`userinfo@host[:port]` strings, omitting a port only when it is the default for that URL's own scheme. HTTPS redirects
to any non-HTTPS scheme return the original status. Ktor's `isSecure` also counts `wss` as secure and would follow an
HTTPS-to-WSS redirect; Rust returns that 3xx too, because its exchange speaks only http and https. Location resolution
keeps the current userinfo when an absolute or scheme-relative reference omits it, and retains the old password when
only a new username is supplied, as Ktor's URL builder does. Kotlin's S3 client assembles request URLs from protocol,
host and port, so the S3 client keeps endpoint userinfo out of initial request URIs. The signed URI is never decoded,
normalized or re-encoded. Deadlines and explicit cancellation drop the unspawned connection driver and socket together.
No thread-interruption arm is needed because the Rust server never interrupts threads. The runtime destructor uses
nonblocking shutdown so a last Arc dropped in an async context cannot panic. Accepted test sockets are explicitly
blocking because platform inheritance differs. Numeric status codes and send counts are bounded without wrapping.

Mirror-state persistence tests below are under `server/src/nativeTest/kotlin/`; structural tests are under
`server/src/test/kotlin/`. The six funnel rows above are now ported; the two decoder-only rows remain in `s3_wire_key`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| MirrorStatePersistTest.kt | persist then reload round-trips the map exactly | `mirror_state::tests::persist_then_reload_round_trips_the_map_exactly` | ported, same two paths and quoted etags |
| MirrorStatePersistTest.kt | an invalidate is durable across a reload | `mirror_state::tests::an_invalidate_is_durable_across_a_reload` | ported, same path, etag and two flushes |
| MirrorStatePersistTest.kt | a missing file loads EMPTY (the cold path) | `mirror_state::tests::a_missing_file_loads_empty_the_cold_path` | ported, missing does-not-exist file |
| MirrorStatePersistTest.kt | unparseable JSON loads EMPTY (the cold path) | `mirror_state::tests::unparseable_json_loads_empty_the_cold_path` | ported, same corrupt document |
| MirrorStatePersistTest.kt | a wrong version number loads EMPTY (the cold path) | `mirror_state::tests::a_wrong_version_number_loads_empty_the_cold_path` | ported, same version 99 document without the Kotlin input's spaces |
| MirrorStatePersistTest.kt | an invalid path name inside the document loads EMPTY (the cold path) | `mirror_state::tests::an_invalid_path_name_inside_the_document_loads_empty_the_cold_path` | ported, same ../escape key |
| MirrorStatePersistTest.kt | persist is crash-safe - temp+ATOMIC_MOVE never leaves a torn file, old or new only | `mirror_state::tests::persist_is_crash_safe_temp_atomic_move_never_leaves_a_torn_file_old_or_new_only` | ported, same two generations and no stray temporary sibling assertion; sequential observations, not a process-crash experiment |
| MirrorStateChokePointTest.kt | the scan actually sees the objectstore source tree (anti-vacuous floor) | `mirror_state::tests::the_scan_actually_sees_the_objectstore_source_tree_anti_vacuous_floor`; `mirror_state::tests::source_walk_includes_nested_rust_files_only` | recursive Rust source scan, finds over five sources and mirror_state.rs; direct guard-variable and chained-lock mutation controls |
| MirrorStateChokePointTest.kt | MirrorState's entries map has exactly two write seams: recordConfirmed and invalidate | `mirror_state::tests::mirror_states_entries_map_has_exactly_two_write_seams_record_confirmed_and_invalidate`; `mirror_state::tests::the_scan_catches_map_mutators_through_chains_and_statement_bearing_closures`; `mirror_state::tests::scan_control_*`; `mirror_state::tests::production_excludes_only_test_items_and_keeps_later_and_nested_production` | both mutators found and map remains private; scans expressions through entries for unknown calls (only known reads exempt), index and compound assignments, deref assignments and &mut borrows, including std::mem/core::mem take, replace and swap; nested call groups are balanced and the walk stops at expression-depth semicolons/braces or an enclosing group's close; 22 positive controls and expression-boundary negatives; renamed guards such as let mut map = self.entries.lock().unwrap(); map.clear(); remain outside scope, as in Kotlin's regex; test items are excluded individually without hiding later production |
| MirrorStateChokePointTest.kt | persist() never mutates the entries map - a FILE operation only | `mirror_state::tests::persist_never_mutates_the_entries_map_a_file_operation_only` | ported, scans the real production method body |
| MirrorStateChokePointTest.kt | R9: no frameworks/objectstore/ main source constructs its own entropy source (SecureRandom) | `mirror_state::tests::r9_no_frameworks_objectstore_main_source_constructs_its_own_entropy_source_secure_random` | ported for Java constructors and Rust RNG constructors; direct shared getrandom OS-byte reads remain permitted |
| Rust regression | successful flushes do not log persist failures | `mirror_state::tests::persist_warns_only_on_failure_with_the_kotlin_message`; `mirror_state::tests::cleanup_errors_other_than_not_found_replace_the_move_result` | tracing subscriber observes, in order: rename success logs nothing; copy-fallback success logs exactly Kotlin's ATOMIC_MOVE unsupported WARN before copying; copy-fallback failure logs that WARN then Kotlin's persist-failed WARN; other move failure logs only the persist-failed WARN; cleanup ignores NotFound, while a real non-NotFound cleanup error replaces either move success or move failure, exercised by replacing the temporary file with a directory through FileAtomics |
| JVM DupOracle.java | repeated entries fields keep the last map; repeated keys within a map keep their first positions | `mirror_state::tests::duplicate_entries_fields_keep_only_the_last_map_and_duplicate_keys_keep_first_positions` | seven fixture cases regenerated from the compiled Kotlin Document serializer with kotlinx-serialization 1.11.0; invalid earlier values still fail decoding |
| nativeTest/.../ObjectMirrorApplyFailureTest.kt | GET-heal apply failure - map-absent CAS whose read-back heal write throws still resolves correctly, no NPE | deferred | `LocalContentStore` and the fake client and mirror-write fault injection in `HybridFixture` are ported. This test still needs `ObjectContentStore`'s unported compare-and-swap and GET read-back heal path. |
| nativeTest/.../ObjectMirrorApplyFailureTest.kt | precondition read-back heal failure - Mismatch still serves the authoritative bucket bytes, entry stays absent | deferred | Requires the ObjectContentStore precondition read-back heal path (obj-cas). The shared fixture provides mirror-write fault injection. |
| nativeTest/.../ObjectMirrorApplyFailureTest.kt | hydrate-apply failure - boot does NOT fail on a single-key mirror-write error, the key stays absent | `object_hydrate::hydrate_apply_failure_boot_does_not_fail_on_a_single_key_mirror_write_error_the_key_stays_absent` | A persistent FileAtomics failure after a successful GET leaves the ETag absent while warm hydrate returns success. |
| ObjectContentStoreExoticFsTest.kt | a poll falls back to copy-and-delete when the mirror filesystem cannot atomically rename | deferred | requires unported ObjectContentStore poll. Direct fallback is covered by `mirror_state::tests::unsupported_atomic_moves_copy_but_other_failures_keep_memory_and_clean_the_temp` and by the forced-copy cases in `object_mirror_support::tests::sweep_panic_keeps_published_target_and_cleans_live_copy_temp` and `object_mirror_support::tests::sweep_io_removes_published_target_and_cleans_live_copy_temp` |
| ObjectContentStoreFetchBoundTest.kt | F2b: hydrate does not re-queue a failed GET into the worklist | `object_hydrate::f2b_hydrate_does_not_re_queue_a_failed_get_into_the_worklist` | Three listed keys receive three GETs; only the one-shot failure leaves no ETag. |
| ObjectContentStoreFetchBoundTest.kt | F4: an all-zero-misdeclaring provider still heals every key, over multiple passes with applies in between | `object_hydrate::f4_an_all_zero_misdeclaring_provider_still_heals_every_key_over_multiple_passes_with_applies_in_between` | Three 100-byte bodies, zero declared sizes, one permit and a 150-byte budget. The third GET sees the first applied file; all ETags are confirmed after exactly three GETs. |
| ObjectContentStoreFetchBoundTest.kt | F5: hydrate terminates when every entry after the first defers, pass after pass | `object_hydrate::f5_hydrate_terminates_when_every_entry_after_the_first_defers_pass_after_pass` | Five 100-byte bodies with zero declarations, one permit and a one-byte budget. The test waits at most 30 seconds and checks all files and ETags. |
| ObjectContentStoreFetchBoundTest.kt | F6: pollOnce under the same misdeclaring provider converges within one cycle | deferred | Requires ObjectContentStore poll (obj-watch). The fixture and store options now expose the fetch byte budget. |
| ObjectContentStoreFetchBoundTest.kt | F6b: the poll's 404 silent-drop survives the shared helper, and the next cycle reconciles it | deferred | requires unported ObjectContentStore poll |
| ObjectContentStoreFetchBoundTest.kt | F8: deferral is structural at production parallelism, with more entries than permits | `object_hydrate::f8_deferral_is_structural_at_production_parallelism_with_more_entries_than_permits` | Sixty-six zero-declared 100-byte objects, 64 permits and a 150-byte budget. A GET observes a prior pass's apply and all keys eventually have files and ETags within 30 seconds. |
| ObjectMirrorNfcSweepTest.kt | a confirmed poll apply sweeps the stale NFC-equivalent sibling; no stale sibling wins a later read | deferred | requires unported ObjectContentStore poll apply |
| ObjectMirrorNfcSweepTest.kt | a REPLACE-IN-PLACE apply still sweeps the stale sibling (O2: no `replacingInPlace` skip) | deferred | requires unported ObjectContentStore poll apply |
| ObjectMirrorNfcSweepTest.kt | a sweep FAILURE leaves state unrecorded and rolls back, then a later poll re-adds + re-sweeps | deferred | requires unported ObjectContentStore poll apply |
| ObjectPollDirtyLiveCheckTest.kt | a dirty mark added mid-poll (after the LIST, before the delete decision) protects the path from deletion | deferred | Requires ObjectContentStore poll (obj-watch) to read the live dirty set. The shared fixture now exposes a mutable dirty journal. |
| ObjectPollDirtyLiveCheckTest.kt | MINOR-1: the poll guard consults the per-path isDirty predicate per candidate | deferred | requires unported ObjectContentStore poll. The fixture lacks an overridable per-path `isDirty` predicate |
| ObjectBootOrderTest.kt | BLOCKING 1: a hydrate GET that FAILS for a mirror-file-missing key invalidates its state entry so a later hydrate re-detects and heals (never wedged absent by the retained old etag) | `object_hydrate::blocking_1_a_hydrate_get_that_fails_for_a_mirror_file_missing_key_invalidates_its_state_entry_so_a_later_hydrate_re_detects_and_heals_never_wedged_absent_by_the_retained_old_etag` | Deleting a confirmed file and failing its first GET clears the old ETag. A second hydrate restores bytes and state. |
| ObjectBootOrderTest.kt | SECURITY: a hostile bucket key that could escape DATA_DIR/mirror on Windows (backslash / drive-letter / traversal) is funnel-rejected on ANY platform - hydrate writes NOTHING outside the mirror root and legit keys in the same batch still hydrate | `object_hydrate::security_a_hostile_bucket_key_that_could_escape_data_dir_mirror_on_windows_backslash_drive_letter_traversal_is_funnel_rejected_on_any_platform_hydrate_writes_nothing_outside_the_mirror_root_and_legit_keys_in_the_same_batch_still_hydrate` | Exercises the real bucket lister and raw-name funnel through hydrate. Only the legitimate key reaches GET, the mirror and mirror state. |
| ObjectContentStoreConcurrencyTest.kt | R11: a racing poll-apply never clobbers a just-in-flight write's etag, and no spurious precondition failure follows the write | deferred | requires unported ObjectContentStore poll apply and CAS sharing the apply monitor. The fixture lacks a configurable poll interval |
| ObjectContentStoreConcurrencyTest.kt | poll-apply failure (JVM FileAtomics fault-injection twin): one key's mirror write throws, is skipped (entry absent), and the batch continues for the other key | deferred | requires unported ObjectContentStore poll batch apply |
| ObjectContentStoreConcurrencyTest.kt | BLOCKING: a MirrorState.persist() fault during a poll cycle is BEST-EFFORT (swallowed) - the cycle still applies the change to the authoritative in-memory map and never throws | deferred | requires unported ObjectContentStore poll; direct failed-flush retention and retry have Rust tests |
| ObjectContentStoreQ8Test.kt | Q8a create: the PUT lands before its ambiguous failure => Created and mirror apply completes | deferred | requires unported ObjectContentStore conditional-write state machine |
| ObjectContentStoreQ8Test.kt | Q8a create: another generation wins after the ambiguous failure => Exists and mirror heals to authority | deferred | requires unported ObjectContentStore conditional-write state machine |
| ObjectContentStoreQ8Test.kt | Q8c unconditional write: two definitive failures exhaust the single retry and leave both stores unchanged | deferred | requires unported ObjectContentStore conditional-write state machine |
| ObjectContentStoreQ8Test.kt | map-absent CAS (a): a cache-miss read-back agrees with baseHash and the PUT succeeds => Written | deferred | requires unported ObjectContentStore conditional-write state machine |
| ObjectContentStoreQ8Test.kt | Q8b: post-Stored mirror-write failure => entry absent, mark-retained Unreadable(true), tagged, immediate reconcile heals, and a subsequent honest re-save precondition-fails (never a lost update) | deferred | requires unported ObjectContentStore conditional-write state machine |
| ObjectContentStoreQ8Test.kt | Q8b create twin: post-create-PUT mirror-write failure => Unreadable(targetMutated=true), no map entry, tagged, mark retained (the C2 field used) | deferred | requires unported ObjectContentStore conditional-write state machine |

Rust-only checks cover six-key persisted order, overwrite/remove/reinsert order, NFC alias overwrite, malformed schema,
JVM lexical/UTF-16 drive behavior (30 oracle rows), JVM version-token behavior (19 oracle rows), duplicate fields,
prefix ignore rules, eligible sidecars, typed NUL failure, unsupported-rename copying, failed move/copy cleanup,
and failed-directory creation followed by successful retry. Frozen inputs are under `tests/fixtures/mirror-state/`
and `tests/fixtures/mirror-funnel/`; the Java oracle sources describe regeneration.

Load acceptance deviations (checked against the compiled Kotlin `MirrorState` with kotlinx-serialization 1.11.0): the
Rust load starts empty where the JVM loaded a bare leading-zero version (`01`), a bare trailing exponent marker (`1e`),
a raw tab inside a string, or an escaped lone or reversed UTF-16 surrogate (after which every JVM persist
fails until that entry changes). Neither server's writer produces such a document, and each difference is a cold miss.

Errors: MirrorKeyFunnel returns `GlobPathError` for the JVM InvalidPathException path. ObjectMirrorFiles does not
catch it; hydrate fails at boot and ObjectContentStore's poll catch logs and abandons the cycle. MirrorState absorbs
I/O/serialization failures on load and I/O failures on persist at the same local boundaries. There is no interruption
catch in these two Kotlin files to translate.

Validation mutation: collecting the persisted entries through `HashMap` made
`mirror_state::tests::several_keys_preserve_insertion_order_through_persist_and_reload` fail on exact serialized key
order (exit 101). Restored insertion-order iteration by editing; the same focused test passed.

## S3 client

`S3ObjectClient.kt` is implemented in `s3_object_client.rs`: S3ObjectClient (ObjectStoreClient's seven operations,
close, constructors sharing Arc<ObjectIo>, list_raw, signed_request and the three read/cap helpers), S3Addressing,
S3ClientConfig, SignedRequest, SigningOptions and ThrottleSleep. Credentials and Authorization use Zeroizing;
Debug omits credentials, signed headers, bodies and endpoints. Config constructor defaults match the JVM server.
The construction counter remains process-wide. The transport owner closes the shared runtime after client users stop;
the client's close revokes admission and cancels its in-flight connection futures.

All 30 S3ObjectClientTest rows above are ported, including B1-B4. The extra tests are:

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | bounded diagnostic text | `s3_object_client::tests::bounded_error_details_match_the_jvm_utf8_and_utf16_oracle` | 24 JVM oracle cases: empty, ASCII, each incomplete UTF-8 width, complete multibyte sequences, stray continuation bytes, invalid lead, UTF-8 surrogates, 500 UTF-16 units including split and whole surrogate pairs, and the 8192-byte boundary. DetailOracle.java beside error-detail.tsv documents regeneration; expected bytes are actual JVM UTF-8 output |
| none (Rust-only) | declared numeric metadata | `s3_object_client::tests::declared_lengths_keep_the_jvm_number_grammar` | 10 Long.parseLong oracle cases, including missing, leading plus, BMP and supplementary decimal digits, signs, overflow and surrounding whitespace; LengthOracle.java beside lengths.tsv documents regeneration |
| none (Rust-only) | accumulator and exact read boundaries | `s3_object_client::tests::buffered_reads_preserve_over_declared_bytes_and_refuse_negative_or_exceeded_caps` | oversend retains all bytes below the cap, oversend at the cap refuses, negative caps refuse even empty content, and zero-length exact bodies succeed |
| none (Rust-only) | chunked body and LIST encoding | `s3_object_client::tests::chunked_content_is_bounded_and_lists_ignore_the_charset_header` | lengthless content retains bytes and enforces the cap; list_raw ignores an advertised UTF-16 charset |
| none (Rust-only) | streamed download truncation and missing target | `s3_object_client::tests::streamed_download_refuses_a_short_body_and_leaves_an_absent_target_untouched` | short wire body refuses as Transport before the explicit streamed-download truncation guard, and GET 404 does not create a target file |
| none (Rust-only) | endpoint URL construction | `s3_object_client::tests::signed_urls_strip_userinfo_endpoint_path_and_query_and_omit_default_host_ports` | exact URI, escaped key, default Host port omission, no endpoint userinfo/path/query, signature recomputation and redacted Debug |
| none (Rust-only) | out-of-range endpoint port | `s3_object_client::tests::an_out_of_range_endpoint_port_is_a_typed_construction_error` | HTTPS 99999, HTTP 65536 and IPv6 99999 refuse before signing or transport, as ClientError::Protocol with the Kotlin port message |
| none (Rust-only) | accepted endpoint ports | `s3_object_client::tests::endpoint_ports_accept_bounds_userinfo_and_ipv6_without_a_port` | HTTP/HTTPS zero selects 80/443 in the signed and generated connection URI and omits the port from signed/wire Host; 65535, leading zeros, signed zero, leading plus, empty ports, userinfo and bracketed IPv6 retain their expected port and Host |
| none (Rust-only) | invalid endpoint port grammar | `s3_object_client::tests::non_numeric_endpoint_ports_are_refused_before_transport` | abc, 8a, h:1:2 and overflowing digit strings refuse in both runtimes with different text; the smoke endpoint check refuses them first with exit 2 |
| none (Rust-only) | invalid redirect port through GET | `s3_object_client::tests::out_of_range_redirect_ports_fail_once_without_backoff` | 302 Location to same-host 99999 returns UrlParser with the Kotlin range cause, exactly one request and no retry sleep |
| none (Rust-only) | close and timeout overrides | `s3_object_client::tests::close_refuses_new_requests_and_bundle_overrides_keep_the_socket_gap_bound` | an open idle client has no active exchange; close is idempotent, stops admission without sending, and a bundle override raises only the whole-call timeout |
| none (Rust-only) | transport activity | `s3_object_client::tests::transport_activity_observes_pending_io_and_drains_after_close` | counts this client's live ObjectIo send futures, with a drop guard for completion/cancellation. Open idle and completed exchanges report false; a real response callback held pending reports true before and immediately after close, then false after cancellation drains it; two wire requests asserted. The old !closed implementation failed the open-idle assertion (exit 101) |
| none (Rust-only) | unsigned engine headers | `s3_object_client::tests::engine_headers_are_unsigned_on_every_request_shape` | four byte-request methods plus streamed PUT, five recorded requests, each carrying Accept: */* and User-Agent: ktor-client outside SignedHeaders; wire signatures recomputed. Before the fix GET lacked Accept (exit 101) |
| none (Rust-only) | exact header duplicates | `s3_object_client::tests::exact_duplicate_header_names_keep_the_last_value_before_signing` | six extra-header entries collapse to five total signed names; exact Content-Type, x-amz-date and custom-name overrides retain the last value. Authorization matches the compiled Kotlin client through AuthorizationOracle.java. The sole production sign call consumes IndexMap entries; all other workspace calls are tests, so exact duplicate names cannot reach the signer from production |
| none (Rust-only) | streaming file digest | `sig_v4_signer::tests::file_hash_streams_multiple_chunks_and_preserves_io_failures` | existing 200000-byte, empty-file, missing-file and directory assertions; temporary directory already uses the descriptive plainbase-sigv4 prefix, with no task name |
| none (Rust-only) | GET timeout classification and retry refusal | `s3_object_client::tests::a_get_timeout_is_ambiguous_closes_the_connection_and_never_retries` | peer accepts a signed GET but never answers; ClientError::Timeout(Exchange), not definitive, one request, no backoff, peer observes connection closure. The peer accepts one connection and stops listening once it closes, so the one-request count cannot see a retry; a retry is caught because its connect is refused (or reset), which changes the error kind |
| none (Rust-only) | PUT timeout after a complete body | `s3_object_client::tests::a_put_timeout_after_the_body_is_ambiguous_and_never_retries` | peer receives the complete signed PUT but never answers; ClientError::Timeout(Exchange), not definitive, one request, peer observes connection closure |
| none (Rust-only) | refused connection classification through the S3 client | `s3_object_client::tests::a_refused_connection_stays_definitive_at_the_client_boundary` | real refused localhost connection returns ClientError::Connect and is definitive; no production connector injection seam exists to count attempts or deterministically model a never-completing connect |
| none (Rust-only) | untrusted TLS classification through the S3 client | `s3_object_client::tests::an_untrusted_tls_peer_stays_ambiguous_at_the_client_boundary` | existing self-signed localhost certificate is rejected by the platform trust configuration; ClientError::Tls remains ambiguous and no HTTP request arrives |
| none (Rust-only) | dropped conditional create connection | `s3_object_client::tests::a_dropped_connection_after_an_exclusive_create_body_never_retries` | peer reads the signed If-None-Match:* body and closes without a response; one PUT, ClientError::Transport, not definitive |
| none (Rust-only) | virtual-host signature over serialized HTTP bytes | `s3_object_client::tests::virtual_host_signatures_match_the_actual_encoded_wire_target_and_host` | sends the signed request over a localhost TCP route without changing the virtual Host header or encoded Unicode path; one recorded request, exact target and Host, signature recomputed from received bytes |
| none (Rust-only) | cancellation during a streamed upload | `s3_object_client::tests::a_cancelled_streamed_put_closes_a_connection_stalled_during_upload` | a 64 MiB sparse file exceeds socket buffers; peer stops reading after headers; cancellation through ObjectIo returns Cancelled, peer sees EOF/reset before receiving the whole file, one signed PUT |
| none (Rust-only) | cancellation while awaiting a PUT response | `s3_object_client::tests::a_cancelled_streamed_put_closes_a_connection_stalled_waiting_for_response` | peer consumes the streamed file then never responds; cancellation through ObjectIo returns Cancelled, peer sees EOF/reset, one signed PUT; both cancellation tests synchronize on the peer's stall and allow 20 seconds rather than a tight wall-clock window |
| none (Rust-only) | counting and never-completing connector | deferred | to the ObjectContentStore job, which owns the counting-connector CAS row and needs a connector seam in `object_io.rs` for it. No seam exists now, and macOS loopback cannot stand in: a full listen backlog answered with a reset or still connected, and a zero connect bound still connected. Until then `object_io::tests::a_connect_deadline_is_definitive_and_later_deadlines_are_ambiguous` pins the mapping (a connect-phase deadline is definitive; mapping it to Timeout turns that test red) but not its wiring into a real hung connect. The refused-connection test pins only refused-connect classification, not attempt counts |
| ObjectContentStoreFactoryTest.kt | the successful real mirror/store recipe transfers and closes its client once | deferred | Requires real ObjectContentStoreFactory assembly (later-ObjectContentStoreFactory). Direct store-to-client close behavior is covered separately. |
| ObjectContentStoreFactoryTest.kt | a named failure after the real mirror/store recipe closes the acquired client | deferred | requires unported real store assembly and the factory cleanup boundary |
| ../BootGateNoObjectConstructionTest.kt | bootGateFor constructs ZERO ObjectContentStores and ZERO S3ObjectClients over a LOCAL config | deferred | requires bootGateFor and the application dependency graph |
| ../koin/LocalBootNoObjectConstructionTest.kt | LOCAL boot resolves ContentStore + HistoryProvider without constructing ObjectContentStore or S3ObjectClient | deferred | requires the application dependency graph and ObjectContentStore |
| ../koin/ObjectBootNoTransportBeforeLockTest.kt | object + git.enabled=true: resolving HistoryProvider and calling gateCheck() constructs zero ObjectContentStore/S3ObjectClient | deferred | requires the application graph and gateCheck |
| ../../ServerPreLockEffectsTest.kt | OBJECT held-lock refusal leaves an absent app database and all resource constructors untouched | deferred | requires the server startup harness, ObjectContentStore and app database openers |
| ../../ServerPreLockEffectsTest.kt | OBJECT held-lock refusal preserves a real v17 app database and search database byte-for-byte | deferred | requires the server startup and old-schema database harness |
| ../../ServerPreLockEffectsTest.kt | objectConstructorFailureOccursOnlyAfterLock refuses before the object opener | deferred | requires runServer and its lock-owned opener wiring |
| ../../ServerPreLockEffectsTest.kt | objectConstructorFailureOccursOnlyAfterLock invokes the object opener after acquisition | deferred | requires runServer and its lock-owned opener wiring |
| ../../ServerPreLockEffectsTest.kt | ordinary LOCAL held-lock refusal preserves an absent app database | deferred | requires runServer and its local app openers |
| ../../ServerPreLockEffectsTest.kt | ordinary LOCAL held-lock refusal preserves a real v17 app database | deferred | requires runServer and its old-schema app database harness |
| ../../ServerPreLockEffectsTest.kt | a retained populated LOCAL directory swap reaches the real gate and refuses without app effects | deferred | requires the real boot gate and server startup harness |
| ../../ServerPreLockEffectsTest.kt | a retained populated LOCAL directory swap preserves prior app and search files under refusal | deferred | requires the real boot gate and server startup harness |
| nativeTest/../ServerPreLockEffectsNativeTest.kt | OBJECT absent database stays untouched under a held lock | deferred | requires server startup and lock-owned app opener wiring |
| nativeTest/../ServerPreLockEffectsNativeTest.kt | OBJECT prior schema stays untouched under a held lock | deferred | requires server startup and the old-schema database harness |
| nativeTest/../ServerPreLockEffectsNativeTest.kt | LOCAL retained key swap refuses without opening the app | deferred | requires server startup and the retained-directory gate |

Errors retain ClientError classifications. Status includes the original reason phrase and bounded detail. Missing
metadata, caps and explicit truncation return ClientError::ObjectStore(ObjectStoreException) with unchanged JVM text;
request construction, signing validation and the transport redirect limit remain Protocol. Redirect port validation
uses ClientError::UrlParser, with the Kotlin URLParserException message and IllegalArgumentException range cause
preserved by the smoke transcript. These variants remain
non-definitive in is_definitive_pre_send; no other workspace consumer matches Protocol for these response failures.
Network and disk failures remain capability errors,
never RootUnavailable or Internal. The Kotlin caller boundaries are ObjectContentStore.compareForCas's runCatching
(failed initial GET becomes Unreadable(false)), compareAndPut's typed Exception branch (definitive versus ambiguous
read-back), the create/write/poll/hydrate boundaries, ObjectContentStore.bootRefusal (TLS/unreachable/self-check),
and S3SmokeCommand.run's probe/cleanup runCatching (FAIL output and nonzero exit). The downstream adapters must retain
these distinctions. No Kotlin InterruptedException arm exists in S3ObjectClient to translate.

The eight explicit ObjectStoreException throws in S3ObjectClient.kt are HEAD missing Content-Length (89), streamed
GET truncation (158), missing ETag (385), unexpected status (389), exact-read truncation (433), exact-read probe over
the cap (444), accumulator chunk over the cap (471), and final accumulated size over the cap (479). The three cap
sites share body_cap in Rust; unexpected status retains ClientError::Status and the CLI's ObjectStoreException name.
The metadata, buffered truncation and GET/LIST cap tests assert the ObjectStore variant, exact messages and unchanged
non-definitive classification. Every URI port goes through object_io's Ktor port rule (`ktor_port`: the text after
the host, a bracketed IPv6 literal or everything up to the first colon, parsed as a JVM `Int` in 0..=65535, zero or
empty meaning unset): endpoint construction and signed_request, transport exchange, host_header and authority_string
through uri_port, and resolve_location directly. resolve_location decides absoluteness from RFC 3986 scheme syntax,
not from whether http::Uri parses the reference, so an absolute Location http::Uri rejects (`http://h:1:2/x`,
`http://h:80:/x`, `http://h:%39/x`) refuses as URLParserException before anything is followed; it is never resolved
as a path under the current authority carrying credentials. The refusal names the Location as sent, fragment
included, with NumberFormatException `For input string: "<port text>"` for a non-numeric or overflowing port and
IllegalArgumentException `Port must be between 0 and 65535, or 0 if not set. Provided: N` for an out-of-range one,
pinned by `malformed_location_ports_refuse_with_the_ktor_parser_failure_never_a_relative_follow` against 19 Ktor
3.5.2 rows (`tests/fixtures/object-io/malformed-locations.tsv`, regenerated by `LocationOracle.java` beside it).
Recorded deviation: three exotic absolute forms Ktor follows refuse in Rust because http::Uri rejects them after the
port rule passes: `http://[::1]8080/x` (Ktor: host `[::1]8080`, port 80), `http://user@h@127.0.0.1:9000/x` and
`http://:80/x` (Ktor: localhost). Refusing an unfollowable redirect is the conservative outcome. The remaining
authority read in resolve_location carries the current authority into relative references; it does not select a
port. Other .port() calls in these crates read SocketAddr values in test peers, not URI ports.

Non-numeric endpoint ports (abc, 8a, h:1:2 and overflowing digit strings) are refused in both runtimes with
different parser text. S3SmokeCommand's endpoint check refuses them before client construction with exit 2.

Compatibility notes: UTF-16 governs the 500-unit diagnostic limit. A lone surrogate at that boundary becomes '?' to
match actual JVM UTF-8 log output; Rust strings cannot retain that surrogate as an internal value. Protocol and
transport error types replace other JVM exceptions, preserving operator text for explicit refusals. Hyper can report an
under-send as a transport error before the explicit length guard, as Ktor also can; a direct clean-EOF body seam pins
the buffered exact-read refusal separately. The streamed-download guard corresponding to Kotlin line 158 is
unreachable through hyper: an incomplete declared body is refused as ClientError::Transport before that guard.
Hyper's HTTP parser can reject malformed Content-Length before metadata parsing;
the metadata helper itself preserves JVM signed/BMP-decimal parsing. Retry jitter uses OS bytes rather than Kotlin's
PRNG; its delay windows and retry count remain the same. Ktor's exact-case signing-seam refusal is retained for
compatibility, while Hyper inserts case-insensitive headers exactly once and preserves raw Content-Type values.

Recorded diagnostic-only deviation: S3WireKey's 80-UTF-16-unit truncation can split a surrogate pair. Kotlin keeps
the lone surrogate in its diagnostic String; Rust String cannot represent it and char::decode_utf16 emits U+FFFD.
This changes diagnostic text only, never the accepted key, decoded bytes, signature, or stored content.

Validation mutation: accepting a clean EOF shorter than Content-Length made
`s3_object_client::tests::a_truncated_get_declared_content_length_short_body_refuses_never_a_silent_short_body` fail
with unwrap_err receiving Ok([104, 101, 108, 108, 111]) (exit 101). Restored the guard by editing; the same test passed.

Validation mutation (throttle and fault tests): retrying a GET whose exchange timed out, both through the backoff sleeper
and without it, made `s3_object_client::tests::a_get_timeout_is_ambiguous_closes_the_connection_and_never_retries` fail
at its Timeout(Exchange) match with `Connect(... ConnectionRefused ...)` (exit 101): the retried connect reached the
peer after it stopped listening. Restored by editing; the full crate suite passed.

## Raw mirror file operations

`ObjectMirrorSupport.kt:1-198` has no assigned Kotlin test declarations or assertion gaps. Kotlin tests that exercise it through
`ObjectContentStore` belong to the poll, hydrate, CAS and object-store integration suites. `ObjectContentStore.kt:1129-1141`
retries a returned write failure once using its display message and lets panics propagate. `delete` returns false on
target IO so the caller retains mirror state (`ObjectContentStore.kt:616-625,697-709`).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | unwind during post-publication sweep | `object_mirror_support::tests::sweep_panic_keeps_published_target_and_cleans_live_copy_temp` | forced copy fallback leaves a live mode-0600 temp at the sweep seam; the original panic propagates, temp disappears and published bytes survive; widening rollback to panics failed on missing published bytes before the mutation was removed |
| none (Rust-only) | typed post-publication sweep IO | `object_mirror_support::tests::sweep_io_removes_published_target_and_cleans_live_copy_temp` | same live copy temp; typed IO rolls back published bytes, cleans the temp and retains the error cause and message |
| none (Rust-only) | atomic move IO without fallback | `object_mirror_support::tests::ordinary_move_error_cleans_temp_without_copying_or_removing_previous_bytes` | permission-denied, unsupported and invalid-input move errors stay typed IO, leave previous bytes and clean the temp; extending the copy fallback to either of the latter kinds returned success and failed the test |
| none (Rust-only) | final cleanup precedence | `object_mirror_support::tests::cleanup_io_takes_precedence_over_sweep_io` | nonempty temp replacement makes cleanup fail with typed IO; that failure supersedes the sweep error after target rollback |
| none (Rust-only) | raw name, lexical escape and no-follow presence | `object_mirror_support::tests::raw_write_and_presence_keep_literal_names_and_refuse_escape_or_final_links` | real write preserves decomposed filename bytes, refuses an escaping key, excludes final symlinks and directories from held-file checks, and replaces a final symlink without writing to its referent |
| none (Rust-only) | targeted and full NFC sweep | `object_mirror_support::tests::targeted_and_full_sweeps_keep_same_file_aliases_and_remove_distinct_stale_spellings` | both modes verify published bytes. On distinct-name volumes the targeted sweep removes the NFD sibling and leaves the mixed spelling for the full sweep to remove. On aliasing volumes the alternate spellings still resolve |
| none (Rust-only) | no-follow NFC sibling filtering | `object_mirror_support::tests::sweeps_skip_real_directories_but_unlink_a_distinct_symlink_to_a_directory` | on distinct-name volumes both sweeps preserve the equivalent directory and the full sweep unlinks a mixed-spelling symlink while its referent survives. On aliasing volumes publication fails before either sweep and the aliased directory survives |
| none (Rust-only) | dangling NFC sibling and retry | `object_mirror_support::tests::a_dangling_distinct_nfc_sibling_fails_identity_check_and_retry_sweeps_again` | on distinct-name volumes both sweep modes report typed identity IO and roll back. After replacing the link with stale bytes, a full-sweep retry removes them. On aliasing volumes publication replaces the aliased link and the write succeeds |
| none (Rust-only) | scan-sidecar order and raw-name-aware delete | `object_mirror_support::tests::paths_adds_metadata_and_delete_uses_retained_raw_name_and_prunes_only_empty_parents` | real scan contributes files before metadata sidecars. Delete prunes empty parents, tolerates a missing file and returns false on target IO. Only distinct-name volumes (Linux in the qualified hosts) distinguish raw-name delete from canonical-name delete. On aliasing APFS both spellings delete the same entry, and the `on_disk_target` assertion only checks the store's resolution |
| none (Rust-only) | mirror-root pruning stop | `object_mirror_support::tests::deleting_the_last_file_keeps_the_empty_mirror_root` | deleting the only file and its empty parent leaves the mirror root empty; removing the root stop removed the root |
| none (Rust-only) | parent symlink pruning | `object_mirror_support::tests::delete_prunes_a_directory_symlink_only_when_its_referent_is_empty` | the same parent link is retained while its referent contains a file and unlinked after the last file is deleted, leaving the referent directory intact |
| none (Rust-only) | targeted sweep during replacement | `object_mirror_support::tests::targeted_sweep_removes_a_distinct_sibling_when_replacing_an_existing_target` | updates the existing target and removes a stale equivalent sibling on distinct-name filesystems; on aliasing filesystems both names still resolve |
| none (Rust-only) | sibling identity and unlink | `object_mirror_support::tests::remove_sibling_keeps_a_link_to_the_target_and_unlinks_a_distinct_file` | independent of Unicode aliasing, a link to the published inode survives and a separate file is unlinked; forcing unequal identity or omitting the unlink failed the corresponding assertion |

Temp creation diagnostics differ when the mirror parent is unwritable. The JVM access-denied message gives the
temporary path alone. Rust preserves the tempfile error, which includes the OS reason and the randomly named
`.pbtmp*.tmp` path. This reaches apply and hydrate warnings and strict hydrate refusal.

A failed creation or write close returns typed IO before publication, preserves prior target bytes, and cleans the temp.

Unix IO diagnostics differ at these Kotlin call sites, as traced through the JDK NIO implementation.

| Failure | JVM message | Rust message |
| --- | --- | --- |
| Creating parents for `a/b/c/d.md` when `a` is unwritable | Names `root/a/b` | Names `root/a/b/c` |
| ENOSPC during the temp write | OS reason only | Temp path and OS reason |
| Fallback copy cannot unlink or create the target | Names only the target | Names `tmp -> target` |
| A self-looping sibling during identity check or a self-looping ancestor during directory creation | Adds ` or unable to access attributes of symbolic link` to the OS reason | Uses the OS reason without that suffix |
| The sweep's parent has been replaced by a file | Path only (`NotDirectoryException`) | Path and `Not a directory` |

Recorded deviation for temp-name length. On macOS with PATH_MAX 1024, a legal short-leaf key with a parent path
of about 993 to 1006 bytes can fit while the JVM's `.pbtmp` plus up to 20 decimal digits plus `.tmp` exceeds the
limit. Rust's 16-byte temp leaf fits and the write can proceed.

`write_raw` and `holds_raw` take the original spelling of a key accepted by `eligible_tree_path`. The
`ObjectContentStore` integration must pass `absolute_normalized(root)` to `ObjectMirrorFiles::new` so parent
pruning stops at the configured mirror root, as it does with the normalized root in Kotlin.

Eligibility and presence retain path-parse failures, and `paths` propagates scan errors. Poll catches eligibility
failures at the LIST boundary (`ObjectContentStore.kt:548-554`) and catches presence and `paths` failures at the
poll-cycle boundary (`:469-481`). Hydrate wraps eligibility failures in `bootRefusal` (`:664-666`), while presence
and `paths` failures propagate out of hydrate to boot (`:670,697`). Presence failures also reach `scan` callers
through the generation check (`:222`). `paths` takes a scan callback on each call. `ObjectContentStore` must supply
its own scan so its liveness and generation-completeness checks apply to the local mirror scan (`:105,203-208`).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ObjectBootOrderTest.kt | hydrate's delete-absent step DOES remove a mirror file absent from LIST and not dirty-journaled | `object_hydrate::hydrates_delete_absent_step_does_remove_a_mirror_file_absent_from_list_and_not_dirty_journaled` | An unjournaled mirror-only page is removed by an empty bucket LIST. |
| ObjectBootOrderTest.kt | finding 2: applying a new raw key removes the stale NFC-equivalent mirror sibling, so exactly one raw file backs each TreePath (no B3 collision serving a stale generation) | `object_hydrate::finding_2_applying_a_new_raw_key_removes_the_stale_nfc_equivalent_mirror_sibling_so_exactly_one_raw_file_backs_each_tree_path_no_b3_collision_serving_a_stale_generation` | An old NFD raw file and a current NFC key leave exactly one file with the current bytes. |
| ObjectBootOrderTest.kt | BLOCKING 2: hydrate's delete-absent phase sweeps an orphaned _folder.yaml sidecar even with EMPTY mirror-state (mirrorFilePaths enumerates sidecars, which scan().files excludes) | `object_hydrate::blocking_2_hydrates_delete_absent_phase_sweeps_an_orphaned_folder_yaml_sidecar_even_with_empty_mirror_state_mirror_file_paths_enumerates_sidecars_which_scan_files_excludes` | With no ETags recorded, hydration removes the orphaned sidecar and keeps the listed page. |

## Close-error handling

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | mirror-state temp close failure | `mirror_state::tests::persist_warns_on_close_failure_and_keeps_disk_and_memory_generations` | failed close logs the persist warning, preserves prior disk bytes and the new in-memory etag, and removes the temp. When close fails inside `createTempFile`, the JVM leaves a hidden temp file and Rust removes it under the owner's clean-output ruling. |
| none (Rust-only) | streamed download close failure and body error precedence | `s3_object_client::tests::streamed_download_reports_close_failure_before_checking_length`; `s3_object_client::tests::streamed_download_closes_after_body_failure_and_returns_the_body_error` | a failed close returns Transport before the length check and leaves downloaded bytes on disk. A failed body still closes, retains its own error, and leaves partial bytes for caller cleanup |
| none (Rust-only) | raw mirror temp close failure | `object_mirror_support::tests::temp_close_failure_preserves_the_target_and_cleans_up` | injected creation and write close failures return typed IO before publication and leave the previous target with no stray temp. When close fails inside `createTempFile`, the JVM leaves a hidden temp file and Rust removes it under the owner's clean-output ruling. |

## Complete bucket listing

`ObjectMirrorSupport.kt:199-259` has no assigned Kotlin test declarations or assertion gaps.
The lister preserves row, client and invalid-path errors for the poll catch
(`ObjectContentStore.kt:548-554`, warning and retry on the next cycle with no mutation) and the
hydrate catch (`:664-666`, operator-facing boot refusal with cause). Poll and hydrate callers supply the client's
single-page list, whose parser refuses a truncated page without a token, and can cancel each page request by driving one page at a time.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | later-page LIST failure | `object_mirror_support::tests::later_page_failure_returns_the_typed_error_and_no_generation` | page one has an eligible key and a continuation token, page two returns a typed body timeout. Returning partial success failed with that key in an Ok generation (exit 101). The mutation was removed by editing |
| none (Rust-only) | pre-LIST durable boundary | `object_mirror_support::tests::captures_rows_and_epoch_once_before_the_first_page` | both pages see one completed capture. The first request adds a binding and advances the epoch, but the complete empty LIST keeps the original binding, row and epoch |
| none (Rust-only) | NFC winner and LIST order | `object_mirror_support::tests::keeps_first_path_order_across_pages_and_selects_the_smallest_raw_nfc_spelling` | the second page replaces the first NFC spelling with the smaller raw spelling in place. A larger spelling and an exact duplicate leave that winner's ETag and advisory size intact. Out-of-prefix and app-owned entries are skipped |
| none (Rust-only) | durable boundary read failure | `object_mirror_support::tests::boundary_failure_prevents_any_list_request` | a typed repository failure stops before the first request and retains its message |
| none (Rust-only) | key decode and path errors | `object_mirror_support::tests::malformed_wire_key_and_invalid_host_path_keep_their_distinct_failures` | malformed percent encoding retains the object-store response error, and a decoded NUL retains the invalid-path error. Both stop before the next page |
| none (Rust-only) | final LIST page with a continuation token | `object_mirror_support::tests::stops_on_an_untruncated_page_with_a_continuation_token` | the lister requests exactly one page when the response is untruncated and still carries a token |
| none (Rust-only) | LIST warnings for out-of-prefix keys and NFC collisions | `object_mirror_support::tests::warns_when_listing_skips_an_outside_key_or_resolves_an_nfc_collision` | the warning names the skipped key and both collision warnings identify the raw winner and loser, whether the winner is new or already listed |

## Object store mirror reads and history transfers

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ObjectContentStoreScanCompletenessTest.kt | a store that has never LISTED vouches for nothing - not even that its mirror is a whole corpus | `object_content_store_scan_completeness::a_store_that_has_never_listed_vouches_for_nothing_not_even_that_its_mirror_is_a_whole_corpus` | same existing empty mirror and incomplete scan. Temporarily treating a missing generation as complete failed the completeness assertion with exit 101. The original decision was restored by editing |
| ObjectMirrorLossTest.kt | a NEVER-hydrated store with no mirror is available and scans empty - the PREVIEW/fresh-install seam | `object_mirror_loss::a_never_hydrated_store_with_no_mirror_is_available_and_scans_empty_the_preview_fresh_install_seam` | same deleted fixture directory, true availability and empty file scan |
| ObjectOutageTest.kt | outage: reads keep serving mirror bytes (delegation is local, no network involved) | `object_outage::outage_reads_keep_serving_mirror_bytes_delegation_is_local_no_network_involved` | same path and bytes with connection refusal armed, same read, scan and list results. An operation hook also detects any attempted call to the fake |
| none (Rust-only) | absent preview mirror and read classification | `object_content_store_core::a_preview_read_miss_reports_no_bytes_even_when_the_mirror_is_absent` | absent preview mirror yields an empty incomplete scan, no manifest and NoBytes |
| none (Rust-only) | generation identity and manifest | `object_content_store::tests::a_complete_listing_requires_a_regular_file_at_the_recorded_etag` | the lister supplies a retained raw spelling and boundary. A stale ETag keeps readable bytes in an incomplete scan, a matching ETag completes it, and a directory at that raw path invalidates it |
| none (Rust-only) | bound mirror liveness | `object_content_store::tests::a_bound_blank_mirror_uses_the_live_listing_and_a_lost_root_keeps_its_io_error` | with the real filesystem probe, an unchanged directory emptied in place reports RootDown while the LIST holds pages. A later empty listing makes it available and complete. Removing the root returns typed scan IO and RootDown |
| none (Rust-only) | durable rebind and local read helpers | `object_content_store_core::rebind_forgets_old_etags_on_disk_without_changing_served_bytes` | reloading state sees the invalidation. Classified read, stat and the Git enumeration use real mirror data, and a tripwire rejects any network call during rebind |
| none (Rust-only) | history transfer contract and transport close | `object_content_store_core::history_bundle_transfers_use_the_reserved_key_and_preserve_absence_and_errors` | records the streaming entry points and 600000 ms overrides, prefixed reserved key, unconditional replacement and file bytes. Missing bundle stays false without a target, connection refusal stays typed, a pre-cancelled ship sends no PUT, and explicit close reaches the client |

Hydration binds the existing local probe, which the core only consults. Mirror reads and scans preserve `RootStoreError::Io`.
`IndexSourceReader.read` classifies scan failure against liveness, while classified read failures reach
`AbsenceClassifier.read` and its caller. An invalid raw host path retains its path error as the source of
`RootStoreError::Other`; ordinary mirror presence is a no-follow check for a regular file. A bundle transfer
preserves `ClientError` for `GitBundleDr.restore` to distinguish missing data from boot refusal and
for `GitBundleDr.shipBestEffort` and its close-time flush to log failures. The Git reconcile receives the
scan error through `reconcileCommit`. The hydrate suite drives real publication and mirror apply;
the core-only tests bind a real filesystem probe and install complete generations returned by the lister.

## Bounded object fetch and packing

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ObjectContentStoreFetchBoundTest.kt | F1: the counter closes a chunk at exactly >= the budget, over fetched bytes and not declared ones | `object_content_store_fetch_bound::f1_the_counter_closes_a_chunk_at_exactly_the_budget_over_fetched_bytes_and_not_declared_ones` | same zero declarations, 100 byte bodies, 200 byte budget, and outcome tags. The prefixed bucket receives just two GETs |
| ObjectContentStoreFetchBoundTest.kt | F2: a 404 and a failure count nothing toward the budget, and neither is deferred | `object_content_store_fetch_bound::f2_a_404_and_a_failure_count_nothing_toward_the_budget_and_neither_is_deferred` | same declarations and 150 byte budget, 404 then one-shot failure then 100 byte body; the handler observes only the failing key with its typed cause |
| ObjectContentStoreFetchBoundTest.kt | F3: no entry is lost or duplicated across the fetch/defer split | `object_content_store_fetch_bound::f3_no_entry_is_lost_or_duplicated_across_the_fetch_defer_split` | same absent and failing keys, fetched lengths, budget and eight ordered outcome keys |
| ObjectContentStorePackingTest.kt | entries under the byte budget pack into one chunk, order preserved | `object_content_store_packing::entries_under_the_byte_budget_pack_into_one_chunk_order_preserved` | same sizes and caps, one chunk in original order |
| ObjectContentStorePackingTest.kt | a chunk closes when the next entry would exceed the byte budget | `object_content_store_packing::a_chunk_closes_when_the_next_entry_would_exceed_the_byte_budget` | same two entries followed by one |
| ObjectContentStorePackingTest.kt | a single entry larger than the budget still gets a chunk, alone | `object_content_store_packing::a_single_entry_larger_than_the_budget_still_gets_a_chunk_alone` | all three entries stay ordered in separate chunks |
| ObjectContentStorePackingTest.kt | an unknown declared size counts as a 1/64 budget share, bounding unknowns per chunk without solo-packing them | `object_content_store_packing::an_unknown_declared_size_counts_as_a_1_64_budget_share_bounding_unknowns_per_chunk_without_solo_packing_them` | one unknown between two known sizes stays in the same chunk |
| ObjectContentStorePackingTest.kt | unknown sizes close a chunk at 64 entries even when the count cap is higher | `object_content_store_packing::unknown_sizes_close_a_chunk_at_64_entries_even_when_the_count_cap_is_higher` | same 70 unknowns pack as 64 and 6 |
| ObjectContentStorePackingTest.kt | the count cap closes a chunk even when bytes remain | `object_content_store_packing::the_count_cap_closes_a_chunk_even_when_bytes_remain` | same 2, 2, 1 grouping |
| ObjectContentStorePackingTest.kt | a Long.MAX_VALUE declared size cannot overflow the budget sum and void the bound | `object_content_store_packing::a_long_max_value_declared_size_cannot_overflow_the_budget_sum_and_void_the_bound` | maximum size stays alone with the other two entries together |
| ObjectContentStorePackingTest.kt | an all-null listing still packs multiple entries per chunk (the count cap can close first) | `object_content_store_packing::an_all_null_listing_still_packs_multiple_entries_per_chunk_the_count_cap_can_close_first` | same five unknowns group as 2, 2, 1 |
| ObjectContentStorePackingTest.kt | no entry is lost or duplicated across any packing | `object_content_store_packing::no_entry_is_lost_or_duplicated_across_any_packing` | matches the Kotlin test's flattened-order check. Rust also checks chunk lengths of 3, 1, 1, 3 derived from the Kotlin packing rule |
| ObjectContentStorePackingTest.kt | empty input packs to no chunks | `object_content_store_packing::empty_input_packs_to_no_chunks` | a zero-entry worklist produces no empty chunk |
| none (Rust-only) | queued budget check | `object_content_store::tests::queued_fetch_rechecks_the_budget_after_acquiring_its_permit` | polls the wave with a GET holding its only permit, then releases a body that fills the budget. Checking only before acquire produced two Fetched outcomes and failed with exit 101. Restoring the post-acquire check gives Fetched and Deferred with one GET |
| none (Rust-only) | in-flight overshoot and ordered apply input | `object_content_store::tests::in_flight_bodies_finish_over_budget_and_outcomes_keep_apply_order` | two admitted GETs return 120 bytes against a 100 byte budget, in reverse order. The bodies and original entries return in input order and the third entry defers |
| none (Rust-only) | invalid fetch limits | `object_content_store_fetch_bound::invalid_fetch_limits_refuse_before_any_get` | zero and negative budgets and zero parallelism return typed errors with the original messages, with no GET |
| none (Rust-only) | cooperative cancellation and cleanup | `object_content_store::tests::cancelling_a_chunk_drops_its_pending_get_before_returning`; `object_content_store::tests::a_cancelled_get_aborts_the_chunk_without_warning_or_launching_the_tail` | token cancellation waits for delayed GET cleanup before returning. A Cancelled GET closes the semaphore, which the test checks directly. Both abort without warning or starting the queued key |
| none (Rust-only) | fatal GET panic | `object_content_store::tests::a_panicking_get_escapes_without_becoming_a_failed_key` | the original panic escapes and the key failure callback is bypassed |

The packing fixture follows Kotlin test inputs and assertions. For `no_lost_entries`, Kotlin tests only flattened order.
The lengths 3, 1, 1, 3 come from the packing rule. The Java oracle can regenerate outputs against compiled Kotlin classes.

The bounded GET passes ordinary `ClientError` values to the hydrate or poll failure callback, the catch boundary
inside Kotlin's fetch helper. The callback owns the warning context. Absence and budget deferral do not call it.
Invalid settings propagate past the fetch helper: hydrate has no enclosing fetch catch and the poller loop catches
the exception at the cycle boundary. A cancelled chunk hands control back to the poller without any outcomes
to apply. Worker panics escape after the remaining GET futures have been disposed of.

## Boot hydration

`ObjectContentStore.kt:658-807,1129-1153,1172-1215` maps to `ObjectContentStore::hydrate`, its chunk and body apply helpers, complete-generation publication, raw write, one retry, mirror delete and `boot_refusal`. `ObjectHydrateError` keeps directory creation, presence, whole-chunk, dirty journal and walk failures typed. LIST refusals retain the Kotlin templates and strict restore refusals retain the Kotlin messages. The original LIST error remains the source of the actionable refusal. Fatal panics propagate and the hydrate never installs a cancellation token. The only callback context difference is that the per-key GET warning originates on the object I/O worker.

Hydrate reads the dirty journal once after fetching and applying, before the delete candidates are enumerated. It publishes the complete generation before fetching and derives scan completeness from live mirror presence and matching ETags. The boot-order test exercises the retained hash decision over real mirror bytes; application admission and Git reconciliation wiring belong to composition.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ObjectBootOrderTest.kt | hydrate-before-reconcile commits a retained dirty mark whose expectedHash matches bucket bytes not yet in the mirror; the inverted order (reconcile against the stale pre-hydrate mirror) drift-skips | `object_hydrate::hydrate_before_reconcile_commits_a_retained_dirty_mark_whose_expected_hash_matches_bucket_bytes_not_yet_in_the_mirror_the_inverted_order_reconcile_against_the_stale_pre_hydrate_mirror_drift_skips` | The stale read fails the retained hash comparison. The post-hydrate read returns bucket bytes and matches it. |
| ObjectBootOrderTest.kt | hydrate's delete-absent step EXCLUDES dirtyPaths(): an unpushed dirty edit survives a boot where its key is LIST-absent from the bucket (mark-precedes-CAS makes this safe, not lucky) | `object_hydrate::hydrates_delete_absent_step_excludes_dirty_paths_an_unpushed_dirty_edit_survives_a_boot_where_its_key_is_list_absent_from_the_bucket_mark_precedes_cas_makes_this_safe_not_lucky` | A real mirror-only file stays readable after the empty LIST when its path is in the dirty journal. |
| ObjectBootOrderTest.kt | finding 1: hydrate re-fetches a mirror file DELETED while its mirror-state entry survived (DATA_DIR/mirror is deletable derived state - it must self-heal on boot, not vanish from the index) | `object_hydrate::finding_1_hydrate_re_fetches_a_mirror_file_deleted_while_its_mirror_state_entry_survived_data_dir_mirror_is_deletable_derived_state_it_must_self_heal_on_boot_not_vanish_from_the_index` | A deleted file with a surviving ETag is absent before hydrate and returns the same bucket bytes afterwards. |
| ObjectContentStoreScanCompletenessTest.kt | a hydrate that DEFERRED an object scans INCOMPLETE - and retains hydrated files in the scan | `object_hydrate::a_hydrate_that_deferred_an_object_scans_incomplete_and_retains_hydrated_files_in_the_scan` | A one-shot GET failure leaves an incomplete walk while the other page remains visible. |
| ObjectContentStoreScanCompletenessTest.kt | a mirror WRITE failure defers the object too - the same incomplete view, from the other site | `object_hydrate::a_mirror_write_failure_defers_the_object_too_the_same_incomplete_view_from_the_other_site` | Persistent mirror write failure leaves the walk incomplete. |
| ObjectContentStoreScanCompletenessTest.kt | a CLEAN hydrate is COMPLETE, and a later clean hydrate CLEARS a previous deferral | `object_hydrate::a_clean_hydrate_is_complete_and_a_later_clean_hydrate_clears_a_previous_deferral` | The second hydrate after a one-shot GET failure restores completeness and the listed page. |
| ObjectContentStoreScanCompletenessTest.kt | a DIRECTORY where a file should be makes the generation INCOMPLETE - a directory exists, and serves no bytes | `object_hydrate::a_directory_where_a_file_should_be_makes_the_generation_incomplete_a_directory_exists_and_serves_no_bytes` | Replace the hydrated file with a directory without changing its ETag. The previously complete walk becomes incomplete. |
| ObjectContentStoreStrictHydrateTest.kt | (a) strict hydrate: a GET failure for a bucket-only key aborts the boot | `object_hydrate::a_strict_hydrate_a_get_failure_for_a_bucket_only_key_aborts_the_boot` | Strict mode refuses the failed GET with the restore message. |
| ObjectContentStoreStrictHydrateTest.kt | (b) strict hydrate: a mirror-WRITE failure after a successful GET aborts the boot | `object_hydrate::b_strict_hydrate_a_mirror_write_failure_after_a_successful_get_aborts_the_boot` | One GET and two failed apply attempts produce the strict mirror-write refusal. |
| ObjectContentStoreStrictHydrateTest.kt | (c) strict hydrate: a delete-phase failure (bucket-absent mirror file that cannot be deleted) aborts the boot | `object_hydrate::c_strict_hydrate_a_delete_phase_failure_bucket_absent_mirror_file_that_cannot_be_deleted_aborts_the_boot` | An ignored dotfile makes the stale target directory nonempty. Deletion fails independently of filesystem privileges and the ETag survives. |
| ObjectContentStoreStrictHydrateTest.kt | a budget DEFERRAL is not one of the three sites: strict hydrate completes and heals every key | `object_hydrate::a_budget_deferral_is_not_one_of_the_three_sites_strict_hydrate_completes_and_heals_every_key` | The deferred third GET witnesses the first applied file. Strict hydrate succeeds with all keys confirmed. |
| ObjectContentStoreStrictHydrateTest.kt | the default (strict = false, warm-boot) still tolerates a GET failure - C4 behavior unchanged | `object_hydrate::the_default_strict_false_warm_boot_still_tolerates_a_get_failure_c4_behavior_unchanged` | Warm hydrate succeeds after one failed GET for an unmirrored key. |
| ObjectMirrorLossTest.kt | a HYDRATED mirror that is deleted makes the store unavailable, and its reads answer RootDown, never NoBytes | `object_hydrate::a_hydrated_mirror_that_is_deleted_makes_the_store_unavailable_and_its_reads_answer_root_down_never_no_bytes` | After removing the hydrated mirror, availability is false, scan returns IO and a classified miss returns RootDown. |
| ObjectMirrorLossTest.kt | a mirror EMPTIED IN PLACE is unavailable - an inode is reusable, so the tree's identity cannot see this | `object_hydrate::a_mirror_emptied_in_place_is_unavailable_an_inode_is_reusable_so_the_trees_identity_cannot_see_this` | The original directory survives with no content and fails availability. A classified miss returns RootDown. |
| ObjectMirrorLossTest.kt | an EMPTY bucket hydrates to an empty mirror and stays available - only a mirror that LOST pages is lost | `object_hydrate::an_empty_bucket_hydrates_to_an_empty_mirror_and_stays_available_only_a_mirror_that_lost_pages_is_lost` | Hydration runs over an existing empty mirror and the empty bucket yields an available, complete and empty walk. |
| ObjectMirrorLossTest.kt | a mirror REPLACED by a different directory is unavailable too - liveness is the tree's identity, not the path's | `object_hydrate::a_mirror_replaced_by_a_different_directory_is_unavailable_too_liveness_is_the_trees_identity_not_the_paths` | Renaming the old tree before creating the blank replacement guarantees distinct directory identities. |
| ObjectOutageTest.kt | outage: object-mode boot (hydrate) against a connect-refusing bucket fails fast, actionably | `object_hydrate::outage_object_mode_boot_hydrate_against_a_connect_refusing_bucket_fails_fast_actionably` | A typed connect rejection triggers the exact endpoint and reachability advice. The original LIST failure remains accessible. |
| ObjectOutageTest.kt | R16: object-mode boot against a TLS/signature-rejecting bucket refuses operator-actionably, naming the TLS cause specifically - never disable certificate validation | `object_hydrate::r16_object_mode_boot_against_a_tls_signature_rejecting_bucket_refuses_operator_actionably_naming_the_tls_cause_specifically_never_disable_certificate_validation` | A typed TLS rejection reaches the TLS-specific refusal with its cause and certificate-validation advice. |
| none (Rust-only) | failed later LIST page preserves the preceding publication | `object_hydrate::a_later_list_page_failure_preserves_the_prior_manifest` | Second page fails after an eligible key on the first page. The prior manifest and mirror bytes remain, with zero new GETs. A temporary partial publication failed the manifest equality assertion with a-new.md in place of old.md (exit 101). The production code was restored by editing and the test passed. |
| none (Rust-only) | manifest is visible before any GET | `object_hydrate::every_list_page_is_visible_in_the_manifest_before_any_get` | Both GET hooks see both pages' keys published and no mirror file from the chunk applied yet. |
| none (Rust-only) | strict GET failure keeps the new manifest visible and scan incomplete | `object_hydrate::a_failed_get_keeps_the_new_manifest_published_and_the_scan_incomplete` | A failed GET leaves the old bytes at an existing path, the newly listed key set and an incomplete scan. |
| none (Rust-only) | a file occupies the derived mirror directory | `object_hydrate::hydrate_refuses_a_file_at_the_mirror_root_before_listing` | Keeps the occupied path and the typed OS cause in the refusal. The file bytes survive and no LIST runs. |
| none (Rust-only) | boot refusal cause text | `object_hydrate::boot_refusal_omits_the_connect_os_error_suffix` | Connect failures omit their numeric OS suffix, including `Connection refused` and `No route to host`. For DNS failures, Rust deliberately retains the resolver message. Kotlin showed the JVM class name `UnresolvedAddressException`. |
