# Ledger: protocol/protocol

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/` that was assessed for this crate.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.
Test names are verbatim, with em dash punctuation represented by a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/WireTypeGoldenTest.kt | treeResponse matches the shared wire golden | `rest::rest_dtos::tests::tree_response_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | pageResponse matches the shared wire golden | `rest_dtos::tests::page_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | pageHtmlResponse matches the shared wire golden | `rest::rest_dtos::tests::page_html_response_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | errorEnvelope matches the shared wire golden | `error_dtos::tests::error_envelope_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. Both ErrorEnvelope and ErrorBody already derive Hash, matching Kotlin data-class hashing; declarations verified during cleanup. |
| frameworks/ktor/WireTypeGoldenTest.kt | searchResponse matches the shared wire golden | `search_dtos::tests::search_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture; constructs the response through all three domain-to-DTO mappings and compares serialized text without converting the response into a Value. |
| frameworks/ktor/WireTypeGoldenTest.kt | writtenResponse matches the shared wire golden | `rest::write_dtos::tests::written_response_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | writtenButUnindexedResponse matches the shared wire golden | `rest::write_dtos::tests::written_but_unindexed_response_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | degradedToProposalResponse matches the shared wire golden | `rest::write_dtos::tests::degraded_to_proposal_response_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | writeConflictEnvelope matches the shared wire golden | `rest::write_dtos::tests::write_conflict_envelope_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | writeConflictEnvelopeDeleted matches the shared wire golden | `rest::write_dtos::tests::write_conflict_envelope_deleted_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | unsupportedEditEnvelope matches the shared wire golden | `rest::write_dtos::tests::unsupported_edit_envelope_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | bodyTooLargeEnvelope matches the shared wire golden | `rest::write_dtos::tests::body_too_large_envelope_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | pageExistsEnvelope matches the shared wire golden | `rest::write_dtos::tests::page_exists_envelope_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | createdResponse matches the shared wire golden | `rest::write_dtos::tests::created_response_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | createdButUnindexedResponse matches the shared wire golden | `rest::write_dtos::tests::created_but_unindexed_response_matches_the_shared_wire_golden` | Ported from independent typed fixtures in `tests/fixtures/rest-dtos/shared.rs`, matching Kotlin constructors. A counted twelve-case check pins JVM bytes; frontend fixture mutations were observed red. |
| frameworks/ktor/WireTypeGoldenTest.kt | previewResponse matches the shared wire golden | `rest::preview_dtos::tests::preview_response_matches_the_shared_wire_golden` | Ported with identical literal DTO values against the committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | historyResponse matches the shared wire golden | `rest::history_dtos::tests::history_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | diffResponse matches the shared wire golden | `rest::history_dtos::tests::diff_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | sessionResponse matches the shared wire golden | `rest::auth_dtos::tests::session_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | tokenListResponse matches the shared wire golden | `rest::auth_dtos::tests::token_list_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | createdTokenResponse matches the shared wire golden | `rest::auth_dtos::tests::created_token_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | auditListResponse matches the shared wire golden | `rest::auth_dtos::tests::audit_list_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | roleListResponse matches the shared wire golden | `rest::auth_dtos::tests::role_list_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | userListResponse matches the shared wire golden | `rest::auth_dtos::tests::user_list_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | listChangesResponse matches the shared wire golden | `proposal_dtos::tests::list_changes_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | changeDetail matches the shared wire golden | `proposal_dtos::tests::change_detail_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | applyResultResponse matches the shared wire golden | `rest::proposal_dtos::tests::apply_result_response_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | conflictedResponse matches the shared wire golden | `rest::proposal_dtos::tests::conflicted_response_matches_the_shared_wire_golden` | Ported; Kotlin's omitted `code` is filled by `ConflictedResponse::new`, whose default the JVM corpus pins. |
| frameworks/ktor/WireTypeGoldenTest.kt | rebasedResponse matches the shared wire golden | `rest::proposal_dtos::tests::rebased_response_matches_the_shared_wire_golden` | Ported; Kotlin's omitted `status` is filled by `RebasedResponse::new`, whose default the JVM corpus pins. |
| frameworks/ktor/WireTypeGoldenTest.kt | createPageRequest carries the client's declared root (multi-root C4) and defaults its other optionals | `rest::write_dtos::tests::create_page_request_carries_the_clients_declared_root_multi_root_c4_and_defaults_its_other_optionals` | Ported through RequestDto with the shared fixture; 315 JVM request cases also exercise the actual type and every decoded UTF-16 field. |
| frameworks/ktor/WireTypeGoldenTest.kt | an omitted root does NOT decode - a create must SAY where the bytes land, and never be read as 'main' | `rest::write_dtos::tests::an_omitted_root_does_not_decode_a_create_must_say_where_the_bytes_land_and_never_be_read_as_main` | Ported through the shared decoder; absent root is a typed decode error. |
| frameworks/ktor/WireTypeGoldenTest.kt | rejectChangeRequest decodes with the omitted comment null | `rest::proposal_dtos::tests::reject_change_request_decodes_with_the_omitted_comment_null` | Ported through the shared REST decoder with the committed fixture entry. |
| frameworks/ktor/WireTypeGoldenTest.kt | the fixture's key set equals the covered-entry set : 31 entries, none silently skipped | `rest::write_dtos::tests::the_fixtures_key_set_equals_the_covered_entry_set_31_entries_none_silently_skipped` | Derived from the JVM `WireTypeGoldenTest.kt` response constructors (29 keys) and its request coverage expression (2 keys), then compared with all 31 frontend fixture keys. No static key list remains. |
| frameworks/ktor/WireTypeGoldenTest.kt | discussion tree setting is optional default-omitted and false round-trips | `rest::rest_dtos::tests::discussion_tree_setting_is_optional_default_omitted_and_false_round_trips` | Encoding assertions ported with the same values. Response decoding is not applicable to emit-only Rust responses; JVM byte cases pin default omission and explicit false. |
| frameworks/ktor/ProposalGoldenTest.kt | propose-edit-pending.json : a 201 ProposeChangeResponse (edit) | `proposal_dtos::tests::propose_edit_pending_json_a_201_propose_change_response_edit` | Ported with the same values; the diff is recomputed with the domain `unified_diff` and substituted into the committed golden. |
| frameworks/ktor/ProposalGoldenTest.kt | propose-create-pending.json : a 201 ProposeChangeResponse (create) | `proposal_dtos::tests::propose_create_pending_json_a_201_propose_change_response_create` | Ported with the same values and substitution. |
| frameworks/ktor/ProposalGoldenTest.kt | change-detail.json : a get_change ChangeDetail (all fields, decision fields null while pending) | `proposal_dtos::tests::change_detail_json_a_get_change_change_detail_all_fields_decision_fields_null_while_pending` | Ported with the same values; `base_hash` comes from the domain `CitationFactory`. |
| frameworks/ktor/ProposalGoldenTest.kt | list-changes.json : a list_changes wrapper object {proposals:[…]} | `proposal_dtos::tests::list_changes_json_a_list_changes_wrapper_object_proposals` | Ported with the same values. |
| frameworks/ktor/ProposalGoldenTest.kt | reject-rejected.json : a 200 reject ChangeDetail (status REJECTED, decision fields populated) | `proposal_dtos::tests::reject_rejected_json_a_200_reject_change_detail_status_rejected_decision_fields_populated` | Ported with the same values and substitutions. |
| frameworks/ktor/ProposalGoldenTest.kt | error-invalid-propose-request.json : the 400 invalid_propose_request envelope | `error_dtos::tests::error_invalid_propose_request_json_the_400_invalid_propose_request_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | error-stale-base.json : the 400 stale_base envelope | `error_dtos::tests::error_stale_base_json_the_400_stale_base_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | error-not-pending.json : the 409 not_pending envelope | `error_dtos::tests::error_not_pending_json_the_409_not_pending_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | error-not-found.json : the 404 not_found envelope (reuses ErrorCodes.NOT_FOUND) | `error_dtos::tests::error_not_found_json_the_404_not_found_envelope_reuses_error_codes_not_found` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-applied.json : a 200 ApplyResultResponse (no warnings) | `rest::proposal_dtos::tests::apply_applied_json_a_200_apply_result_response_no_warnings` | Ported with the same values and substitution. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-conflicted.json : a 409 ConflictedResponse (code=conflicted + current_hash) | `rest::proposal_dtos::tests::apply_conflicted_json_a_409_conflicted_response_code_conflicted_current_hash` | Ported with the same values; the default `code` comes from `ConflictedResponse::new`. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-not-pending.json : the 409 not_pending envelope (the double-approve loser / already-terminal) | `error_dtos::tests::apply_not_pending_json_the_409_not_pending_envelope_the_double_approve_loser_already_terminal` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-failed.json : the 422 apply_failed envelope (STABLE 'unreadable' message, no raw cause) | `error_dtos::tests::apply_failed_json_the_422_apply_failed_envelope_stable_unreadable_message_no_raw_cause` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-not-found.json : the 404 not_found envelope (apply of an unknown id) | `error_dtos::tests::apply_not_found_json_the_404_not_found_envelope_apply_of_an_unknown_id` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | invalid-create-content.json : the 400 invalid_create_content envelope (a create blob the patcher refused) | `error_dtos::tests::invalid_create_content_json_the_400_invalid_create_content_envelope_a_create_blob_the_patcher_refused` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-pending.json : a 200 RebasedResponse (status=PENDING, re-pinned base + recomputed diff) | `rest::proposal_dtos::tests::rebase_pending_json_a_200_rebased_response_status_pending_re_pinned_base_recomputed_diff` | Ported with the same values and substitutions; the default `status` comes from `RebasedResponse::new`. |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-not-conflicted.json : the 409 not_conflicted envelope | `error_dtos::tests::rebase_not_conflicted_json_the_409_not_conflicted_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-gone.json : the 422 apply_failed envelope for a deleted rebase target | `error_dtos::tests::rebase_gone_json_the_422_apply_failed_envelope_for_a_deleted_rebase_target` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | the status string set is the frozen append-only six | `proposal_dtos::tests::the_status_string_set_is_the_frozen_append_only_six` | Ported; also pins the order and that each domain status maps to its own name. |
| frameworks/ktor/ProposalGoldenTest.kt | operation casing round-trips wire <-> domain <-> wire for BOTH edit and create | `proposal_dtos::tests::operation_casing_round_trips_wire_domain_wire_for_both_edit_and_create` | Ported through the shared REST decoder and the domain `value_of`. |
| frameworks/ktor/WriteGoldenTest.kt | a created-but-unindexed 201 carries url:null (no fabricated /docs/… from the raw path) | `rest::write_dtos::tests::a_created_but_unindexed_201_carries_url_null_no_fabricated_docs_from_the_raw_path` | Ported with identical values and the present-null assertion. |
| frameworks/ktor/ReadAuthzRouteTest.kt | get_page_metadata happy path: id/path/url/permalink/content_hash/commit/title/headings, headings document order | `read_authz_route::get_page_metadata_happy_path_id_path_url_permalink_content_hash_commit_title_headings_headings_document_order` | The enforced read-only response contains the `commit` key, the original page fields and the sole heading `doc`. |
| frameworks/ktor/WriteGoldenTest.kt | the drift reason enum is EXACTLY {content_changed, page_moved, page_deleted}; id_changed is NOT a member | `write_conflict_reason::tests::the_drift_reason_enum_is_exactly_content_changed_page_moved_page_deleted_id_changed_is_not_a_member` | Ported with identical set membership and forbidden reason. |
| nativeTest/frameworks/protocol/ProposeCommandParserNativeTest.kt | canonical id grammar accepts uppercase hyphenated and rejects compact malformed forms | `canonical_ids::tests::canonical_id_grammar_accepts_uppercase_hyphenated_and_rejects_compact_malformed_forms` | Ported with the identical uppercase, compact and malformed inputs, including shared matcher identity. The existing exact-length test also refuses a valid ID with one trailing hex digit for both consumers; changing == 36 to >= 36 was observed red. |
| nativeTest/frameworks/protocol/ProposeCommandParserNativeTest.kt | command parsing preserves compact ids roots paths precedence and UTF-8 bytes | `propose_command_parser::tests::command_parsing_preserves_compact_ids_roots_paths_precedence_and_utf_8_bytes` | Ported with the same inputs and expected values. |
| frameworks/ktor/RestGoldenTest.kt | error envelopes match the frozen goldens (§A4 codes; regex decides 400-vs-404, never JDK leniency) | `conformance::rest_golden::error_envelopes_match_the_frozen_goldens_a4_codes_regex_decides_400_vs_404_never_jdk_leniency` | The short UUID and encoded asset traversal return 400. The unknown v4 UUID and missing by-path page return 404. Each matches its frozen error envelope. |
| frameworks/ktor/RestGoldenTest.kt | an UPPERCASE {id} path parameter resolves to the same page; the response carries lowercase | `conformance::rest_golden::an_uppercase_id_path_parameter_resolves_to_the_same_page_the_response_carries_lowercase` | The uppercase UUID returns 200 with the complete deploy-guide golden and lowercase response ID. |
| frameworks/mcp/McpSurfaceTest.kt | propose_change is STRUCTURAL parity with POST /api/v1/changes (all fields except the freshly minted id) | `mcp_surface::propose_change_is_structural_parity_with_post_api_v1_changes_all_fields_except_the_freshly_minted_id` | The composed MCP and REST adapters return equal decoded status and unified diff fields, distinct string proposal IDs, and a canonical MCP ID. |
| frameworks/mcp/McpSurfaceTest.kt | page tools reject missing, non-string, and non-canonical ids with the frozen invalid_page_id envelope | `mcp_surface::page_tools_reject_missing_non_string_and_non_canonical_ids_with_the_frozen_invalid_page_id_envelope` | All three real page tools produce an error flag and `invalid_page_id` text for absent, numeric, and malformed ID arguments. |
| frameworks/mcp/McpSurfaceTest.kt | get_change distinguishes malformed ids from well-formed unknown ids | `mcp_surface::get_change_distinguishes_malformed_ids_from_well_formed_unknown_ids` | Absent, numeric, and malformed proposal IDs yield `invalid_propose_request`. A canonical but unknown ID yields `not_found`. |
| ChokePointArchitectureTest.kt | the scan sees every expected file in every registered root | `choke_point_architecture::the_scan_sees_every_expected_file_in_every_registered_root` | Checks the expected Rust source inventory across the route, MCP and protocol roots, including unique roots and all 44 corresponding source files. |
| ChokePointArchitectureTest.kt | no route-facing source references a raw mutator type, facade impl, or grant mint | `choke_point_architecture::no_route_facing_source_references_a_raw_mutator_type_facade_impl_or_grant_mint` | Scans production code in all three roots for the raw authority and facade tokens, the Rust grant constructors, `GrantMint` and test mint functions. Comments are excluded. |

Rust-only checks: the full current Kotlin error vocabulary; non-null required fields and strict unknown-field refusal;
JVM compact bytes, declaration order and escaping (all 32 controls, quotes, slashes, backslashes, non-ASCII and supplementary
characters); explicit nulls and encoded defaults; ordered conflict-set iteration; whole-string ASCII/version-agnostic ID
boundaries; and all 4,608 single-ASCII-character canonical ID mutations (708 accepted by the JVM regex).

RestJson is a serde convention, as required by the protocol package plan, rather than a wrapper API. The Java oracle used
kotlinx.serialization 1.11.0 and compiled ErrorEnvelope/ErrorBody/RestJson from the main checkout. The two DTO declarations
and RestJson source match this worktree; the compiled ErrorCodes lacks five later constants, so all 60 constants are
checked against this worktree's Kotlin source instead. No Gradle or HTTP/MCP harness was run.

The JVM oracle also decoded `{}` through the compiled nullable-default RejectChangeRequest serializer and re-encoded
`{"comment":null}`. A test-only serializer probe in rest_json.rs pins these same bytes. RejectChangeRequest is now
ported as a decode-only request DTO (`rest/proposal_dtos.rs`), whose `{}` decoding is in the REST request corpus.

Validation mutation: temporarily renamed ErrorBody.message to `description` with serde rename. The test
`error_dtos::tests::error_encoding_matches_jvm_bytes_for_order_and_escaping` failed on the first byte comparison.
The rename was removed by editing before the final gates.

Kotlin paths are relative to `server/src/test/kotlin/com/plainbase/`; a `nativeTest/` prefix stands for
`server/src/nativeTest/kotlin/com/plainbase/`.
Rust paths are inside `server-rs/crates/plainbase-protocol/src/`.

## json_tree.rs

The pr-json-tree entry is Rust-only and assigns no Kotlin file or Kotlin test. Its parser acceptance,
source rendering and compact serialization are checked against 1,262 JVM cases in `oracle.tsv` and
1,060 additional numeric cases in `numbers.tsv`. `JsonTreeOracle.java` documents regeneration using
the compiled `RestJson` and kotlinx.serialization 1.11.0. The oracle retains all 962 fixed cases and
the first 300 distinct random cases outside the fixed set, in original order. The numeric supplement
is unchanged.

The downstream request-parser tests that use the tree are recorded under `discussion_request_parser.rs`
below, where they are ported.

## discussion_request_parser.rs

Every DiscussionRequestParserTest and DiscussionRequestUnicodeNativeTest test is ported with its Kotlin name.
The three MCP discussion parser cases below run through the composed MCP transport and guarded facade.
The [HTTP ledger](../http/mcp.md#discussion-tool-results) records discussion tool behavior.
DiscussionRoutesTest runs through the discussion routes. Six parser-facing cases below run over the Rust HTTP
routes and real discussion facade, including the POST preflight matrix.
See the discussion HTTP route cases at the end of this ledger for routing, topology and media-type coverage.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject structural fields before selection size | `discussion_request_parser::tests::should_reject_structural_fields_before_selection_size` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should parse one effective JSON value and preserve comment bytes | `discussion_request_parser::tests::should_parse_one_effective_json_value_and_preserve_comment_bytes` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject an already decoded deeply nested tree with a typed refusal | `discussion_request_parser::tests::should_reject_an_already_decoded_deeply_nested_tree_with_a_typed_refusal` | Ported with the same 64, 65 and 12,000 levels; the 12,000-level tree is dropped by `JsonTree`'s iterative `Drop`, without which the test thread's stack overflows (observed with that line disabled). |
| frameworks/protocol/DiscussionRequestParserTest.kt | should count only JSON containers outside quoted strings | `discussion_request_parser::tests::should_count_only_json_containers_outside_quoted_strings` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should accept only exact anchor forms and bounded decimal offsets | `discussion_request_parser::tests::should_accept_only_exact_anchor_forms_and_bounded_decimal_offsets` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject client commit and stored capture fields | `discussion_request_parser::tests::should_reject_client_commit_and_stored_capture_fields` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should enforce comment byte bounds without altering content | `discussion_request_parser::tests::should_enforce_comment_byte_bounds_without_altering_content` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should parse IDs, cursors and query limits with strict token grammar | `discussion_request_parser::tests::should_parse_ids_cursors_and_query_limits_with_strict_token_grammar` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject wrong field types hashes and anchor shapes | `discussion_request_parser::tests::should_reject_wrong_field_types_hashes_and_anchor_shapes` | Ported with the same inputs; Kotlin's `empty(null)` is `empty(None)`. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should enforce quote UTF-8 bytes and preserve paired surrogate text | `discussion_request_parser::tests::should_enforce_quote_utf_8_bytes_and_preserve_paired_surrogate_text` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject malformed canonical IDs and query duplicates | `discussion_request_parser::tests::should_reject_malformed_canonical_ids_and_query_duplicates` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should select MCP list mode and enforce required strings and query types | `discussion_request_parser::tests::should_select_mcp_list_mode_and_enforce_required_strings_and_query_types` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should preflight MCP Unicode depth and serialized byte cap before field grammar | `discussion_request_parser::tests::should_preflight_mcp_unicode_depth_and_serialized_byte_cap_before_field_grammar` | Ported with the same inputs; the lone-surrogate key is built directly as a UTF-16 `JsonText`, as Kotlin's `buildJsonObject` does. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should accept only four closed MCP argument forms | `discussion_request_parser::tests::should_accept_only_four_closed_mcp_argument_forms` | Ported with the same inputs and expected codes. |
| nativeTest/frameworks/protocol/DiscussionRequestUnicodeNativeTest.kt | escaped lone surrogates are refused and pairs retain UTF-8 bytes | `discussion_request_parser::tests::escaped_lone_surrogates_are_refused_and_pairs_retain_utf_8_bytes` | Ported with the same inputs and expected codes. |
| nativeTest/frameworks/protocol/DiscussionRequestUnicodeNativeTest.kt | MCP preflight validates decoded Unicode and depth before byte cap | `discussion_request_parser::tests::mcp_preflight_validates_decoded_unicode_and_depth_before_byte_cap` | Ported with the same inputs and expected codes. |
| frameworks/mcp/McpDiscussionTest.kt | should store the last decoded duplicate body through the MCP parser and guarded facade | `mcp_discussion::should_store_the_last_decoded_duplicate_body_through_the_mcp_parser_and_guarded_facade` | A raw POST supplies both body keys to the production decoder. A detail call reads the last decoded string with its spaces and emoji intact. |
| frameworks/mcp/McpDiscussionTest.kt | should cap all four decoded argument objects before facade entry | `mcp_discussion::should_cap_all_four_decoded_argument_objects_before_facade_entry` | All four emoji-padded argument objects return the `body_too_large` tool error and the 80-byte limit before any facade call or audit. |
| frameworks/mcp/McpDiscussionTest.kt | should reject invalid optional fields and client commit before the facade | `mcp_discussion::should_reject_invalid_optional_fields_and_client_commit_before_the_facade` | The eight optional-field, field-type, and client commit cases return the expected tool error codes with zero facade calls and audit rows. |
| frameworks/ktor/DiscussionRoutesTest.kt | deep arrays return invalid_request_body before audit or files | `discussion_routes::deep_arrays_return_invalid_request_body_before_audit_or_files` | The 12,000 nested arrays fit under the byte cap and return 400 `invalid_request_body`. Audit and discussion files stay empty. |
| frameworks/ktor/DiscussionRoutesTest.kt | deep objects return invalid_request_body before audit or files | `discussion_routes::deep_objects_return_invalid_request_body_before_audit_or_files` | The 12,000 nested objects fit under the byte cap and return 400 `invalid_request_body`. Audit and discussion files stay empty. |
| frameworks/ktor/DiscussionRoutesTest.kt | JSON delimiters escapes and duplicate body fields retain the final string | `discussion_routes::json_delimiters_escapes_and_duplicate_body_fields_retain_the_final_string` | HTTP create and detail persist the final decoded markdown, including delimiters, quote, backslash and bracket, with one audit row. The first-value mutation stored `old` and failed the markdown assertion. |
| frameworks/ktor/DiscussionRoutesTest.kt | discussion path id wins over query id for comment and malformed paths remain invalid | `discussion_routes::discussion_path_id_wins_over_query_id_for_comment_and_malformed_paths_remain_invalid` | Add targets and audits the path discussion, preserving the other discussion's bytes. A malformed resolve path returns 400 `invalid_request_body` and leaves files and audit count unchanged despite a valid query id. |
| frameworks/ktor/DiscussionRoutesTest.kt | unknown discussion and comment targets refuse with precise codes before mutation | `discussion_routes::unknown_discussion_and_comment_targets_refuse_with_precise_codes_before_mutation` | Missing detail and add target return 404 `discussion_not_found`. Missing edit target returns 404 `comment_not_found`. A malformed purge id returns 400 `invalid_request_body`, preserving audit count and discussion bytes. |
| frameworks/ktor/DiscussionRoutesTest.kt | POST extraction and preflight refuse before gate or file access | `discussion_routes::post_extraction_and_preflight_refuse_before_gate_or_file_access` | The composed router gives extraction, CSRF, and media refusals precedence. It preserves the original JSON, UTF-8, quote, comment, and body cap refusals with no audit rows or discussion files. |

Rust-only checks: `a_1e2_request_at_the_413_cap_is_measured_by_its_compact_encoding` (source text at the
524,288-byte cap containing `1e2` is refused because it encodes as `100.0`; two bytes shorter is accepted);
`a_non_finite_literal_is_an_encoding_failure_not_a_request_refusal` (`1e9999` gives `McpPreflightError::Unencodable`,
which Kotlin's MCP funnel answers as `internal`); and
`the_jvm_oracle_corpus_matches_number_spellings_refusal_order_and_the_size_cap`, 324 JVM cases in
`tests/fixtures/discussion-request-parser/oracle.tsv`: 41 number spellings at both block offsets, the three MCP
`limit` sites and the preflight cap on both sides of each spelling's encoded length; the real envelope cap for
`1e2`, `1E2`, `-0`, `00000000001` and `1`; an absent argument object; and refusal order around unpaired
surrogates and nesting. `DiscussionRequestParserOracle.java` regenerates it from the compiled Kotlin parser
(main checkout build, compiled after its sources) with kotlinx.serialization 1.11.0. The parser and every source
it reaches (DiscussionIds, PageId, RootName, Anchor, SelectionResolver, DiscussionFacade, DiscussionReads,
CanonicalIds, RestJson) are byte-identical to this worktree; ErrorDtos differs only by five later constants and one
doc comment, and every code the parser uses is in both.

Validation mutation: the offset grammar accepted `-0`. The corpus test failed on its first `-0` row
(`preview`, `block_start:-0`: Rust `ok ... blockStart=0`, JVM `refused 400 invalid_request_body Invalid block
offset`). The Kotlin offset test lists no `-0`, so only the corpus catches it. The mutation was removed by editing.

## Request and response DTOs

Rust files: `discussion_dtos.rs`, `discussion_transport_facade.rs`, `proposal_dtos.rs`, `read_dtos.rs`, `rest_dtos.rs`,
`propose_command_parse.rs`, `propose_command_parser.rs`, `rest/auth_dtos.rs`, `rest/history_dtos.rs`,
`rest/proposal_dtos.rs`, and the shared request decoder in `rest_json.rs`. The WireTypeGoldenTest and ProposalGoldenTest
rows for these DTOs are updated in place above. Response DTOs derive only `Serialize` (production only encodes them),
so a Kotlin encode-then-decode round trip is ported as the encoding compared byte for byte with the JVM's encoding of
the same value. Request DTOs have no encoder, so a Kotlin round trip of a request is ported as decoding the JVM's
encoding of the same value. Route-level tests are listed only where their assertion is about these DTOs' output.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Ok edit: a valid edit yields ProposeCommand.Edit with the UTF-8 proposed_content bytes | `propose_command_parser::tests::ok_edit_a_valid_edit_yields_propose_command_edit_with_the_utf_8_proposed_content_bytes` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an unknown root on a CREATE is invalid_root - and the CODE rides on the parse, so both surfaces answer it | `propose_command_parser::tests::an_unknown_root_on_a_create_is_invalid_root_and_the_code_rides_on_the_parse_so_both_surfaces_answer_it` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an OMITTED root on a CREATE is invalid_root - never a silent proposal into main | `propose_command_parser::tests::an_omitted_root_on_a_create_is_invalid_root_never_a_silent_proposal_into_main` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an EDIT with NO root still parses - the pin is optional, and omitted means resolve from the page id | `propose_command_parser::tests::an_edit_with_no_root_still_parses_the_pin_is_optional_and_omitted_means_resolve_from_the_page_id` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an ILLEGAL-SLUG root is the SAME invalid_root, never a 500 - a wire string can fail two ways, one answer | `propose_command_parser::tests::an_illegal_slug_root_is_the_same_invalid_root_never_a_500_a_wire_string_can_fail_two_ways_one_answer` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | a create into a REGISTERED extra root parses to that root | `propose_command_parser::tests::a_create_into_a_registered_extra_root_parses_to_that_root` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | every OTHER malformed field keeps its EXISTING code byte-for-byte (the new code is additive, not a reshape) | `propose_command_parser::tests::every_other_malformed_field_keeps_its_existing_code_byte_for_byte_the_new_code_is_additive_not_a_reshape` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an EDIT root pin is GRAMMAR-only here: an unregistered-but-legal slug parses (no pre-auth leak); a malformed one is invalid_root | `propose_command_parser::tests::an_edit_root_pin_is_grammar_only_here_an_unregistered_but_legal_slug_parses_no_pre_auth_leak_a_malformed_one_is_invalid_root` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Ok create: a valid create yields ProposeCommand.Create with the target path + bytes | `propose_command_parser::tests::ok_create_a_valid_create_yields_propose_command_create_with_the_target_path_bytes` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid shared-field rows | `propose_command_parser::tests::invalid_shared_field_rows` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid edit rows | `propose_command_parser::tests::invalid_edit_rows` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid create rows | `propose_command_parser::tests::invalid_create_rows` | Ported with the same inputs and expected values. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | validation precedence preserves the first invalid field and exact code/message | `propose_command_parser::tests::validation_precedence_preserves_the_first_invalid_field_and_exact_code_message` | Ported with the same twelve cases. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid target_path rows reject traversal / absolute / empty-segment for BOTH edit and create | `propose_command_parser::tests::invalid_target_path_rows_reject_traversal_absolute_empty_segment_for_both_edit_and_create` | Ported with the same inputs and expected values. |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | the PB-PROPOSE-1 request DTOs DECODE through RestJson natively (E3) | `proposal_dtos::tests::the_pb_propose_1_request_dtos_decode_through_rest_json_natively_e3` | Ported with the same text (including the trimIndent newline and leading space) through the shared REST decoder. |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | the PB-PROPOSE-1 response DTOs ENCODE+DECODE round-trip through RestJson natively | `proposal_dtos::tests::the_pb_propose_1_response_dtos_encode_decode_round_trip_through_rest_json_natively` | Ported with the same values as an exact JVM byte comparison; response DTOs are encode-only. |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | checkApprove enforced deny+allow holds natively | not applicable | Its subject is the domain PolicyService over the SQLite repositories, not a DTO. |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | the proposals table exists in the migrated native DB | plainbase-store `database_factory::tests::the_proposals_table_exists_in_the_migrated_native_db` | Ported in the [store ledger](../store/sqldelight.md#proposal-repository). |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | the P1b apply-decision core + apply-rebase DTOs are native-proven (dispositionOf + reflection-free round-trip) | `rest::proposal_dtos::tests::the_p1b_apply_decision_core_apply_rebase_dtos_are_native_proven_disposition_of_reflection_free_round_trip` | ApplyResultResponse, ConflictedResponse, and RebasedResponse retain the exact JVM byte witnesses, as does DegradedToProposalResponse in `rest::write_dtos::tests::the_p1b_apply_decision_core_apply_rebase_dtos_are_native_proven_disposition_of_reflection_free_round_trip`. Response decoding is not applicable to emit-only responses. The original disposition inputs are asserted by `plainbase_domain::service::apply_disposition::tests::the_p1b_apply_decision_core_apply_rebase_dtos_are_native_proven_disposition_of_reflection_free_round_trip`. |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | unifiedDiff completes on a large input under the image (no OOM, no stall) | not applicable | Its subject is the domain `unified_diff`. |
| nativeTest/frameworks/ktor/ReadDtoNativeTest.kt | tree discussion false round-trips and default true stays omitted in native | `rest::rest_dtos::tests::tree_discussion_false_round_trips_and_default_true_stays_omitted_in_native` | Same encoding assertions on the Rust executable. Response decoding is not applicable to emit-only Rust responses; JVM bytes cover both flag values. |
| nativeTest/frameworks/ktor/ReadDtoNativeTest.kt | the PB-READ-2 response DTOs ENCODE+DECODE round-trip through RestJson natively | `read_dtos::tests::the_pb_read_2_response_dtos_encode_decode_round_trip_through_rest_json_natively` | Ported with the same values as an exact JVM byte comparison; response DTOs are encode-only. |
| nativeTest/frameworks/ktor/ReadDtoNativeTest.kt | the PRODUCTION permalink emitter is rooted in-image | not applicable | Its subject is the domain `Permalink` and `RootedPageId`. |
| frameworks/ktor/dto/AuthDtoRoundTripTest.kt | LoginRequest round-trips through RestJson | `rest::auth_dtos::tests::login_request_round_trips_through_rest_json` | The encode half is the JVM's encoding of the same value, decoded by the shared REST decoder. |
| frameworks/ktor/dto/AuthDtoRoundTripTest.kt | LoginResponse + SessionResponse use snake_case csrf_token and round-trip | `rest::auth_dtos::tests::login_response_session_response_use_snake_case_csrf_token_and_round_trip` | Ported with the same values and substring checks; the decode half is an exact JVM byte comparison. |
| frameworks/ktor/dto/AuthDtoRoundTripTest.kt | the setup/reset/change/admin DTOs round-trip with their snake_case wire fields | `rest::auth_dtos::tests::the_setup_reset_change_admin_dtos_round_trip_with_their_snake_case_wire_fields` | The four request DTOs decode the JVM's encoding of the same values; the snake_case checks run on that text. |
| frameworks/ktor/dto/AuthDtoRoundTripTest.kt | the user list/create responses never carry a password/hash field | `rest::auth_dtos::tests::the_user_list_create_responses_never_carry_a_password_hash_field` | Ported with the same values, plus an exact JVM byte comparison. |
| frameworks/ktor/dto/AuthDtoRoundTripTest.kt | a malformed LoginRequest body throws SerializationException (the route's 400, never 500) | `rest::auth_dtos::tests::a_malformed_login_request_body_throws_serialization_exception_the_routes_400_never_500` | Ported with the same body. |
| nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt | native setup and reset reject plain media then consume the same token as JSON | `auth_dto_content_negotiation_native::native_setup_and_reset_reject_plain_media_then_consume_the_same_token_as_json` | Both plain requests return 415 without cookies. The same bootstrap body as JSON returns 201 and a working session cookie. The same reset body as JSON returns 204 without a cookie, revokes the live session, and enables the new password. |
| nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt | valid plain form credentials cannot mint a native login cookie | `auth_dto_content_negotiation_native::valid_plain_form_credentials_cannot_mint_a_native_login_cookie` | The original plain body with valid credentials and Origin returns 415 `unsupported_media_type`, issues no cookie, and leaves the client anonymous. |
| nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt | native login accepts JSON charset without Origin with the same valid credentials | `auth_dto_content_negotiation_native::native_login_accepts_json_charset_without_origin_with_the_same_valid_credentials` | The original body with quoted UTF-8 charset and absent Origin returns 200 and a session cookie that authenticates the next request. |
| nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt | login + session DTOs round-trip through RestJson natively with no reflect-config triple | partial (`mechanics`), `auth_dto_content_negotiation_native::login_session_dtos_round_trip_through_rest_json_natively_with_no_reflect_config_triple` | The real routes return 200 with `csrf_token`, 200 with `"authenticated":false` for the cookieless session, and 400 for the malformed login. The GraalVM reflection configuration claim is inapplicable to Rust. |
| nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt | the A4b admin token + audit + role DTOs round-trip through RestJson natively | partial (`mechanics`), `auth_dto_content_negotiation_native::the_a4b_admin_token_audit_role_dtos_round_trip_through_rest_json_natively` | The enforced proxy fixture uses the real app metadata key and double-submit CSRF. Mint returns 201 and the list bodies contain `tokens`, `entries`, and `roles`. The GraalVM reflection configuration claim is inapplicable to Rust. |
| frameworks/ktor/ProposalRouteTest.kt | F4 matrix: every invalid combination maps to its pinned code/status and persists nothing | `proposal_route::f4_matrix_every_invalid_combination_maps_to_its_pinned_code_status_and_persists_nothing` | All 15 original requests return 400 with the pinned code and leave the proposals list empty. Parser messages have separate coverage in ProposeCommandParserTest and the propose corpus. |
| frameworks/ktor/ProposalRouteTest.kt | reject requires JSON and rejects a malformed body | `proposal_route::reject_requires_json_and_rejects_a_malformed_body` | Rejects the original plain-text request with 415 and the truncated JSON object with 400 `invalid_propose_request`. RejectChangeRequest decoding also has REST corpus coverage. |
| frameworks/ktor/routes/ProposalRoutes.kt | Submit and reject with `Content-Type: application/jſon` (U+017F) | Intentional divergence | Ktor accepts the subtype because the JDK's case-insensitive comparison folds long s to `s`. Rust uses ASCII case-insensitive media-type comparison and returns 415 `unsupported_media_type`, following the owner's decision to exclude JVM artifacts. |
| frameworks/ktor/ReadGoldenTest.kt | validate-links-broken.json : the PINNED 2-unresolved + 1-broken-anchor gate (master §2.6 acceptance 3) | `conformance::read_golden::validate_links_broken_json_the_pinned_2_unresolved_1_broken_anchor_gate_master_2_6_acceptance_3` | The composed route returns 200 and matches the frozen list with `broken_missing`, `blocked_scheme` and `broken_anchor`. The working page link and same-page anchor are absent from the report. |
| frameworks/ktor/ReadGoldenTest.kt | validate-links-clean.json : a page whose every link + anchor resolves reports `{broken:[]}` | `conformance::read_golden::validate_links_clean_json_a_page_whose_every_link_anchor_resolves_reports_broken` | The composed route returns 200 and matches `validate-links-clean.json` with an empty `broken` array. |
| frameworks/ktor/ReadGoldenTest.kt | page-metadata.json : a get_page_metadata projection (id/path/url/content_hash/commit/title/headings) | `conformance::read_golden::page_metadata_json_a_get_page_metadata_projection_id_path_url_content_hash_commit_title_headings` | The 200 metadata response matches the full projection, including the URL, headings and SHA-256 recomputed from `broken.md`. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (deploy-guide) | `conformance::rest_golden::get_api_v1_pages_id_matches_the_frozen_golden_deploy_guide` | The 200 response matches `page-deploy-guide.json`, the independently recomputed hash, explicit null fields and the root-qualified citation grammar. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (index.md) | `conformance::rest_golden::get_api_v1_pages_id_matches_the_frozen_golden_index_md` | The 200 response matches `page-index.json`, including the URL and the `docs` segment and independently recomputed hash in the citation URI. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/by-path/{path} returns the IDENTICAL shape and values as by-id | `conformance::rest_golden::get_api_v1_pages_by_path_path_returns_the_identical_shape_and_values_as_by_id` | Both routes return 200. The by-path result equals the by-ID result and the full deploy-guide golden. |
| frameworks/ktor/DiscussionRoutesTest.kt | real HTTP writes publish immediately and preserve mutation nulls | `discussion_routes::real_http_writes_publish_immediately_and_preserve_mutation_nulls` | Runs through the composed router and real stores. The original mutation, page and root lists, detail and preview match the frozen Kotlin JSON, including explicit nulls. All write statuses and audit counts are pinned. |
| frameworks/discussion/DiscussionWireGoldenTest.kt | page-level list and detail preserve null wire fields and raw Markdown safety | plainbase-testkit `discussion_projection::page_level_list_and_detail_preserve_null_wire_fields_and_raw_markdown_safety` | Compares the whole list JSON and the detail anchor with the Kotlin test's expected values, built from the committed REST discussion goldens with the fixture's ids, page path, starter and clock substituted, and the anchor's content hash filled in. Checks raw Markdown, escaped script markup, the rooted link and successful projection without a registered page store. See [the testkit ledger](../testkit/discussion.md). |
| nativeTest/frameworks/mcp/McpErrorContainmentNativeTest.kt | toolResult contains failures and still encodes direct success in the native image | plainbase-http `mcp::plainbase_mcp_server::tests::tool_result_contains_failures_and_still_encodes_direct_success_in_the_native_image` | Calls the compiled Rust result helper directly with the same failure sentinel and an empty `ListChangesResponse`. Checks the content count and text, the error flag, and the exact compact error and success bytes. |

Rust-only checks, each against the JVM through an oracle beside its corpus (kotlinx.serialization 1.11.0, kotlin-stdlib
2.4.20, and the compiled Kotlin classes of the main checkout, whose sources for these files and every domain type they
reach match this worktree and predate their classes; `WriteDtos.kt` is newer than its classes, but the compiled
CreatePageRequest has the source's six fields and the corpus shows its declared defaults):

- `rest_json::tests::the_jvm_rest_corpus_matches_decode_from_string_for_every_request_dto`: 725 cases in
  `tests/fixtures/request-decoding/rest.tsv`. The full mutation set on ProposeChangeRequest and on CreatePageRequest's
  table (the one class with all three field kinds) covers absent, null and wrong-typed values, duplicates in every
  order, unknown, empty, mis-cased and escaped keys, comma forms, ten whitespace classes at every token boundary, null
  boundaries, every raw control, escapes and unpaired surrogates, top-level shapes and trailing text. Every other REST
  request DTO gets the present, absent, null and number pins.
- `rest_json::tests::the_jvm_mcp_corpus_matches_decode_from_json_element`: 659 cases in `mcp.tsv`, the same texts
  through `parseToJsonElement` then `decodeFromJsonElement`. The tree here is RestJson's; the real MCP tree comes from
  the SDK's lenient JSON, which the MCP transport unit owns.
- `propose_command_parser::tests::the_jvm_propose_corpus_matches_parse_propose_command`: 269 cases in `propose.tsv`
  through the compiled Kotlin parser: Kotlin's whitespace set at every blank check, UUID and hash grammar edges, NFC and
  traversal target paths, root grammar and registration, and unpaired surrogates in every field.
- `rest_json::tests::the_jvm_response_corpus_matches_rest_json_bytes` and the per-file mapping tests: 64 cases in
  `tests/fixtures/response-encoding/responses.tsv`, exact `encodeToString` bytes for every response DTO. Kotlin defaults
  come from the generated default constructors, and the `map.` rows run Kotlin's own domain-to-DTO functions, so
  Kotlin's `Instant.toString` renders their timestamps.
- `discussion_transport_facade::tests::the_facade_is_object_safe_and_shareable` and
  `read_dtos::tests::the_metadata_and_link_report_mappings_project_the_domain_fields`.

Falsification: the REST corpus run once against a throwaway serde-derive decoder (`deny_unknown_fields`, `Option` with
`default`) went red on 56 of its 344 ProposeChangeRequest rows: 15 duplicate-key rows, 3 missing-comma rows, the
top-level array, 5 unpaired-surrogate rows and 32 raw-control rows. The throwaway test was removed.

Recorded fail-closed deviation: `parse_propose_command` converts every field as Kotlin's `encodeToByteArray()` writes it,
so an unpaired surrogate becomes `?`, which is exactly Kotlin's bytes for `proposed_content` and every message. A
`target_path` holding an unpaired surrogate is refused, on edit and create, as `target_path is not a valid
content-relative path: '<path with ?>'` (`invalid_propose_request`), before the `?` conversion could make it pass.
Kotlin accepts it at propose time (`TreePath.of` takes the segment; a create row is stored) and the JDK refuses it at
the first filesystem use (`Path.resolve("a\uD800.md")` threw `InvalidPathException` on JDK 25). Rust refuses it up
front so it never writes a path the client did not send. `rationale` is still a recorded deviation: Kotlin keeps the
unpaired surrogate, Rust holds `?`. Responses carry `rationale` only as read back from the stored row, and the parsed copy
goes only to the repository insert (`ProposalService`), where xerial binds UTF-8 and writes `?` too, so no
client-visible difference is reachable.
Test: `propose_command_parser::tests::a_lone_surrogate_target_path_is_refused_on_edit_and_create_never_rewritten_to_a_question_mark`.

Validation mutations, each removed by editing:
- The ChangeSummary mapping emitted its instant with fixed milliseconds. `proposal_dtos::tests::the_summary_and_detail_mappings_match_the_jvm_mapping_bytes`
  failed on its first row (`created_at` Rust `2023-11-14T22:13:20.000Z`, JVM `2023-11-14T22:13:20Z`).
- The REST decoder refused a duplicate key. `rest_json::tests::the_jvm_rest_corpus_matches_decode_from_string_for_every_request_dto`
  failed on its first duplicate row (`"operation"` twice: Rust `refused`, JVM `ok operation=second`).

Search response encoding coverage:

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen sentinel single-hit golden (score-normalized) | `search_golden::get_api_v1_search_matches_the_frozen_sentinel_single_hit_golden_score_normalized` | The real search hit has a finite JSON number for its score, and its normalized tree matches the golden with the live content hash and present-null commit. |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen zero-hit golden (empty result is success, §A1) | `search_golden::get_api_v1_search_matches_the_frozen_zero_hit_golden_empty_result_is_success_a1` | The real HTTP response preserves the empty result shape and 200 status. |
| frameworks/ktor/SearchGoldenTest.kt | invalid_query error envelopes match the frozen goldens (§A1/§A5; messages name the rule) | not applicable | Asserts query validation and ErrorEnvelope, not SearchDtos. |
| frameworks/ktor/SearchGoldenTest.kt | the malformed-percent-encoding envelope matches the frozen golden (§A1 family; raw socket : never a 500) | not applicable | Asserts HTTP query decoding and ErrorEnvelope, not SearchDtos. |
| frameworks/ktor/SearchGoldenTest.kt | nullable hit fields serialize present-and-NULL on the wire (§A2: url, heading_id, heading_text, commit) | `search_golden::nullable_hit_fields_serialize_present_and_null_on_the_wire_a2_url_heading_id_heading_text_commit` | The two real `quagga` hits carry one canonical URL and one present-null URL. Both carry present-null heading fields, an empty heading path and present-null citation commit and heading ID. |
| frameworks/ktor/SearchRouteShapeContract.kt (Fts5SearchRouteShapeTest) | a hit response carries every frozen §A2 field with its frozen type, nullables present-null | `search_route_shape_contract::fts5_search_route_shape::a_hit_response_carries_every_frozen_a2_field_with_its_frozen_type_nullables_present_null` | The `quagga` response checks both hits' JSON field types and present-null fields, with one null URL and one null heading ID. The total must decode as a long, including from a JSON string. |
| frameworks/ktor/SearchRouteShapeContract.kt (Fts5SearchRouteShapeTest) | a zero-hit response keeps the identical top-level shape with an empty hits array | `search_route_shape_contract::fts5_search_route_shape::a_zero_hit_response_keeps_the_identical_top_level_shape_with_an_empty_hits_array` | The `xyzzyplugh` response is a 200 with the common top-level shape, a total that decodes as the long 0 and an empty hits array. |
| frameworks/ktor/SearchRouteShapeContract.kt (Fts5SearchRouteShapeTest) | an §A1 violation answers the frozen error-envelope shape with the cross-engine code | `search_route_shape_contract::fts5_search_route_shape::an_a1_violation_answers_the_frozen_error_envelope_shape_with_the_cross_engine_code` | The empty `q` response is a 400 with an `error` object, `invalid_query` code and string message. |
| frameworks/ktor/SearchInvariantTest.kt | scores are finite and non-increasing in hit order (§A4) | `search_invariant::scores_are_finite_and_non_increasing_in_hit_order_a4` | The demo-docs `deploy` response is nonempty and each score is a finite JSON number in descending or tied order. |
| frameworks/ktor/SearchInvariantTest.kt | highlight offsets are well-formed per §A3, incl. the surrogate-boundary rule (non-BMP fixture) | `search_invariant::highlight_offsets_are_well_formed_per_a3_incl_the_surrogate_boundary_rule_non_bmp_fixture` | The `launch` search over `rockets.md` yields at least one hit. Each returned range decodes as integer UTF-16 offsets and must be in bounds, ordered and non-overlapping, with neither endpoint splitting a surrogate pair. |
| frameworks/ktor/SearchInvariantTest.kt | citation coherence: a search citation verifies against the concurrent GET /pages/{id} (§B7) | `search_invariant::citation_coherence_a_search_citation_verifies_against_the_concurrent_get_pages_id_b7` | Each demo-docs `deploy` hit's citation hash and path equal those returned by its by-ID page read over the same published index. |
| frameworks/ktor/SearchInvariantTest.kt | url and title agree with the tree endpoint (§B7: snapshot fields, never engine copies) | `search_invariant::url_and_title_agree_with_the_tree_endpoint_b7_snapshot_fields_never_engine_copies` | Each `deploy` hit's URL and title equal those of the matching page ID in the demo-docs tree. |
| frameworks/ktor/SearchRootScopeTest.kt | root scope reaches the real engine before pagination and authorization precedes root disclosure | `search_root_scope::root_scope_reaches_the_real_engine_before_pagination_and_authorization_precedes_root_disclosure` | The two-root FTS index returns more than 20 hits globally and one for `extra`, with the scoped total still one beyond the window. The vanished root gives 503 in open mode, then the unavailable and unknown pins both give 401 under enforcement. |
| frameworks/ktor/MultiRootRuntimeTest.kt | both roots serve: pages, tree entries in D7 order, and cross-root search hits | `multi_root_runtime::both_roots_serve_pages_tree_entries_in_d7_order_and_cross_root_search_hits` | Both by-path reads return 200, the tree lists available `docs` then `extra`, and `q=body` yields hits from both roots through the composed HTTP module. |
| frameworks/ktor/MultiRootRuntimeTest.kt | search DROPS hits from a root that is not serving (a live search must never surface stale content) | `multi_root_runtime::search_drops_hits_from_a_root_that_is_not_serving_a_live_search_must_never_surface_stale_content` | Deletes the extra tree and rebuilds, then requires nonempty `q=body` results with `docs` as the only root on the wire. |
| nativeTest/frameworks/ktor/SearchRouteNativeTest.kt | search endpoint serves assembled hits and the invalid_query envelope natively | `search_route_native::search_endpoint_serves_assembled_hits_and_the_invalid_query_envelope_natively` | The compiled Rust route with the frontend fixture and file-backed FTS returns the single `capacitor` hit with its indexed ID, canonical URL, title and heading citation. Empty `q` returns 400 `invalid_query`. |
| acceptance/ForeverApiGoldenSuite.kt | PB-SEARCH-1: the search snapshot corpus (5 frozen-shape tests, score-normalized) | deferred | `conformance::forever_api_golden_suite::pb_search_1_the_search_snapshot_corpus_5_frozen_shape_tests_score_normalized` selects the five standalone score-normalized search golden cases and requires five successes. The macOS sandbox denied the malformed-percent case's loopback bind. The coordinator owns the unsandboxed execution and closure. |
| frameworks/ktor/SearchGrammarTest.kt | search rejects an unregistered root instead of returning global matches | `search_grammar::search_rejects_an_unregistered_root_instead_of_returning_global_matches` | The demo-docs search for `deploy` scoped to `missing-space` returns 400 with `invalid_root`. |
| frameworks/ktor/SearchGrammarTest.kt | root syntax is validated and an unavailable scoped root is not an empty search | `search_grammar::root_syntax_is_validated_and_an_unavailable_scoped_root_is_not_an_empty_search` | Empty, uppercase and duplicate root pins return 400 with `invalid_root`. The encoded `docs` pin returns 200. After the live root is marked vanished, the scoped search returns 503 and the unscoped search returns 200. |
| frameworks/ktor/SearchGrammarTest.kt | q boundary: 512 UTF-16 code units is accepted, 513 is rejected (§A1) | `search_grammar::q_boundary_512_utf_16_code_units_is_accepted_513_is_rejected_a1` | The 512-character ASCII query returns 200 and echoes 512 UTF-16 units. The 513-character query returns 400. |
| frameworks/ktor/SearchGrammarTest.kt | q is trimmed before validation and echoed trimmed (§A2 query field) | `search_grammar::q_is_trimmed_before_validation_and_echoed_trimmed_a2_query_field` | The route decodes `%20deploy%20` and responds 200 with `deploy` in the query field. |
| frameworks/ktor/SearchGrammarTest.kt | a + in q decodes to a space : form encoding, adjudicated and frozen (§A1) | `search_grammar::a_plus_in_q_decodes_to_a_space_form_encoding_adjudicated_and_frozen_a1` | The raw `incident+runbook` query returns 200 and echoes `incident runbook`. |
| frameworks/ktor/SearchGrammarTest.kt | limit range is 1–100 inclusive with default 20; offset is 0–10000 inclusive with default 0 (§A1) | `search_grammar::limit_range_is_1_100_inclusive_with_default_20_offset_is_0_10000_inclusive_with_default_0_a1` | Both requests return 200 and echo limit and offset, first as the defaults 20 and 0, then as the explicit minimums 1 and 0. |
| frameworks/ktor/SearchGrammarTest.kt | limit/offset ceilings are accepted exactly (limit=100, offset=10000) | `search_grammar::limit_offset_ceilings_are_accepted_exactly_limit_100_offset_10000` | The request returns 200 with limit 100 and offset 10000. |
| frameworks/ktor/SearchGrammarTest.kt | a repeated q takes the FIRST value : pinned de facto behavior | `search_grammar::a_repeated_q_takes_the_first_value_pinned_de_facto_behavior` | `q=alpha&q=beta` returns 200 and echoes `alpha`. Selecting the last value makes this assertion fail with `beta`. |
| frameworks/ktor/SearchGrammarTest.kt | lenient int forms : pinned de facto behavior of the strict-integer rule | `search_grammar::lenient_int_forms_pinned_de_facto_behavior_of_the_strict_integer_rule` | `020` and `%2B20` return 200 and echo limit 20. A raw `+20` returns 400 because form decoding gives it a leading space. |
| frameworks/ktor/SearchGrammarTest.kt | the 512-unit limit measures the TRIMMED q : trailing whitespace beyond 512 raw units is fine | `search_grammar::the_512_unit_limit_measures_the_trimmed_q_trailing_whitespace_beyond_512_raw_units_is_fine` | A 512-unit ASCII value followed by three encoded spaces returns 200 and echoes 512 UTF-16 units. |
| frameworks/ktor/SearchGrammarTest.kt | unknown parameters are ignored : additive evolution (§A1) | `search_grammar::unknown_parameters_are_ignored_additive_evolution_a1` | With `syntax=lucene&foo=bar`, the request returns 200 and still echoes `deploy`. |
| frameworks/ktor/SearchGrammarTest.kt | operator characters in q are plain text, never an engine syntax error (§A1 forever rule) | `search_grammar::operator_characters_in_q_are_plain_text_never_an_engine_syntax_error_a1_forever_rule` | All ten encoded query values return 200 through real FTS5, including operators, a literal percent sign, two C0 controls and a supplementary character. |
| frameworks/ktor/SearchGrammarTest.kt | raw malformed percent-escapes in the query string answer 400 invalid_query : never a 500 (§A6 lone-% rule) | deferred | `search_grammar::raw_malformed_percent_escapes_in_the_query_string_answer_400_invalid_query_never_a_500_a6_lone_rule` sends all seven original request targets to the composed module over HTTP/1. The sandbox denied loopback. The u-read coordinator owns the rerun and row closure after observing all seven refusals. |

Rust-only check: `search_dtos::tests::search_responses_match_jvm_encode_to_string_bytes` loads 22 cases from
`tests/fixtures/search-dtos/cases.json` and compares against `oracle.tsv`, generated by the adjacent
`SearchDtosOracle.java` against the main checkout's compiled classes using JDK 25, kotlin-stdlib 2.4.20 and
kotlinx.serialization 1.11.0. SearchDtos.kt matches this worktree byte for byte and predates those classes.
The test runs all three domain-to-DTO mappings and checks field order, present-null and empty optionals, two-hit
ordering, escaped text, non-BMP snippets with UTF-16 ranges, signed Int bounds and Long.MAX_VALUE, signed zero,
JDK plain/scientific notation thresholds, integral doubles, the tie-even score, minimum subnormal/normal and maximum
doubles, plus refusal of NaN and both infinities. The shared serializer omits the final period and partial-JSON
suffix from the JVM's non-finite diagnostic; the test explicitly accounts for that existing diagnostic difference.
The JVM side builds `SearchHitDto` and `CitationDto` directly (the citation `uri` rebuilt as `Citation.uri` does), so
Kotlin's `toDto` field copies are compared by reading, not by the oracle.
A non-finite score is a serde encoding error, never JSON null. Kotlin's catch sites, which the route and MCP ports must
reproduce: REST `respondRest` encodes inside `guarded`, which does not catch `SerializationException`, so KtorServer's
StatusPages `exception<Throwable>` logs "unhandled error serving <uri>" at ERROR and answers 500 `internal_error`
"Internal server error"; the MCP search tool encodes in `jsonResult` inside `catchingErrors`, whose `mcpFailureResult`
else-arm logs "MCP tool failed" and answers the `internal` "Internal error" tool result. Kotlin encodes the whole body
before it picks a status, so the Rust route must encode to a buffer first (not stream with `to_writer`), or a failed
encode becomes a truncated 200. Both ports must also embed the `serde_json::to_string`/`to_vec` text: nesting the DTO
as a `serde_json::Value` (`to_value`, `json!`) re-parses the raw score, so `1.0E20` is written as `1e+20` (observed
by the embedding regression under a temporary `to_value` mutation).
No production provider is shown to produce a non-finite score: the FTS5 provider reads SQLite's NULL for a NaN bm25 as
0.0, as xerial `getDouble` does; an infinity would need bm25 to overflow under fixed weights (reasoning, not run).

Validation mutation, restored by editing: remove `score`'s `serialize_kotlin_double` attribute so serde writes it.
`search_dtos::tests::search_responses_match_jvm_encode_to_string_bytes` failed on `tie-even`: serde emitted
`-199209330011556.62`, the JVM emitted `-1.9920933001155662E14`.

REST preview, tree, HTML and write DTO coverage. The HTTP goldens use the composed module and real index fixtures.
The create identity cases use that index directly to reach collision and cross-root states. The direct DTO goldens
exercise serialization independently of the routes.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/WriteGoldenTest.kt | write-put-ok.json : a 200 Written is exactly {content_hash, commit:null}; warning ABSENT | `conformance::write_golden::write_put_ok_json_a_200_written_is_exactly_content_hash_commit_null_warning_absent` | The composed PUT returns 200 and exactly the byte-derived `content_hash` and present-null `commit`. The golden excludes `warning`. |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok.json : a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | `conformance::write_golden::write_post_ok_json_a_201_create_returns_id_url_content_hash_commit_null_warning_absent` | The composed POST returns 201 with the seeded ID, `/docs/guides/golden-create`, the hash of the exact composed bytes and present-null `commit`. The golden excludes `warning`, and the snapshot supplies the same URL. |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok-unicode.json : a 201 create's url is the slugified urlPath, NOT the raw on-disk path | `conformance::write_golden::write_post_ok_unicode_json_a_201_creates_url_is_the_slugified_url_path_not_the_raw_on_disk_path` | The composed POST returns 201 and matches the golden for `Café Ω`, including the byte-derived hash. The published page and response both carry `/docs/guides/caf%C3%A9-%CF%89`. |
| frameworks/ktor/WriteGoldenTest.kt | the 201 identity falls back to the /p/{root}/{id} permalink for a path-space loser (no fabricated /docs/<raw path>) | `conformance::write_golden::the_201_identity_falls_back_to_the_p_root_id_permalink_for_a_path_space_loser_no_fabricated_docs_raw_path` | In the seeded collision `a-b.md` has a null canonical URL. The create identity resolver returns its exact ID and rooted `/p/docs/{id}` permalink. |
| frameworks/ktor/WriteGoldenTest.kt | the 201 resolves by the WRITTEN LOCATION, so a bare id held by another root can never leak its url | `conformance::write_golden::the_201_resolves_by_the_written_location_so_a_bare_id_held_by_another_root_can_never_leak_its_url` | With the minted ID held in `extra`, the create identity resolver returns the published identity at `docs:guides/ours.md` and `/docs/guides/ours`. |
| frameworks/ktor/WriteGoldenTest.kt | write-conflict-content-changed.json : a 409 drift carries reason + current_* (structural) | `conformance::write_golden::write_conflict_content_changed_json_a_409_drift_carries_reason_current_structural` | The landed PUT returns 200. The stale PUT returns 409 and matches the full golden with the landed text, byte-derived hash and original path. |
| frameworks/ktor/WriteGoldenTest.kt | write-conflict-content-changed.json : a current_content with quotes and backslashes round-trips | `conformance::write_golden::write_conflict_content_changed_json_a_current_content_with_quotes_and_backslashes_round_trips` | The landed PUT returns 200 and the stale PUT returns 409. Substitution in the parsed golden preserves the landed quotes and backslashes and compares the entire envelope. |
| frameworks/ktor/WriteGoldenTest.kt | write-conflict-page-deleted.json : a 409 page_deleted (a PROVEN absence) has current_* all null | `conformance::write_golden::write_conflict_page_deleted_json_a_409_page_deleted_a_proven_absence_has_current_all_null` | An accepted operator proof retires the removed file's binding before PUT. The 409 matches the golden with `page_deleted` and all three `current_*` fields present-null. |
| frameworks/ktor/WriteGoldenTest.kt | write-unsupported-slug.json : a 422 slug change is code+field, NO reason key | `conformance::write_golden::write_unsupported_slug_json_a_422_slug_change_is_code_field_no_reason_key` | Editing `original-slug` to `new-slug` returns 422. The exact golden includes the error code and `slug` field and excludes a `reason` key. |
| frameworks/ktor/WriteGoldenTest.kt | degraded-to-proposal.json : a 202 DegradedToProposalResponse is {degraded:true, proposal_id, status:PENDING, unified_diff} | `rest::write_dtos::tests::degraded_to_proposal_json_a_202_degraded_to_proposal_response_is_degraded_true_proposal_id_status_pending_unified_diff` | Ported with identical values and the existing REST golden; default degraded=true is also checked against JVM bytes. |
| frameworks/ktor/WriteGoldenTest.kt | create-degraded-to-proposal.json : a 202 DegradedToProposalResponse from POST /pages (the create twin; same DTO) | `rest::write_dtos::tests::create_degraded_to_proposal_json_a_202_degraded_to_proposal_response_from_post_pages_the_create_twin_same_dto` | Ported with identical values and the existing REST golden. |
| frameworks/ktor/WriteGoldenTest.kt | adversarial RAW fidelity : a BOM file and an invalid-UTF-8 file round-trip GET→PUT byte-identically | `conformance::write_golden::adversarial_raw_fidelity_a_bom_file_and_an_invalid_utf_8_file_round_trip_get_put_byte_identically` | For both original byte sequences, GET returns 200 with the quoted hash. PUT accepts that validator, returns 200 with the same `content_hash`, and leaves the disk bytes identical. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id}/html matches the frozen golden (html markup itself is non-frozen) | `conformance::rest_golden::get_api_v1_pages_id_html_matches_the_frozen_golden_html_markup_itself_is_non_frozen` | The 200 response matches the HTML DTO golden after replacing its markup with the placeholder. The original markup supplies the pinned heading IDs, rooted page and asset links, and numeric source markers. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/tree matches the SHAPE-scoped golden (M4: types, membership, field values incl url) | `conformance::rest_golden::get_api_v1_tree_matches_the_shape_scoped_golden_m4_types_membership_field_values_incl_url` | The composed 200 tree matches `tree.json` after neutral child sorting and masking canonical minted IDs. Seeded IDs, node types, membership, flags and URLs remain part of the comparison. |
| frameworks/ktor/RestGoldenTest.kt | tree child ORDERING matches the documented (not frozen) collation : updatable with review | `conformance::rest_golden::tree_child_ordering_matches_the_documented_not_frozen_collation_updatable_with_review` | The composed 200 tree walks in served order and matches all 54 ordered `type:path` entries, including the empty root path. |
| frameworks/ktor/WriteRouteTest.kt | a CAS Unreadable is 503 content_unreadable; nothing written | `write_route::a_cas_unreadable_is_503_content_unreadable_nothing_written` | The real store handles reads and scanning. Its CAS replacement returns the simulated permission denial without modifying the file. The PUT returns 503 `content_unreadable` and the file retains its original bytes. |
| frameworks/ktor/WriteRouteTest.kt | an over-cap body is 413 body_too_large with the configured max_bytes; nothing written | `write_route::an_over_cap_body_is_413_body_too_large_with_the_configured_max_bytes_nothing_written` | A body of cap plus one ASCII `a` bytes with its actual length returns 413 `body_too_large` and the configured `max_bytes`. The file retains its original bytes. |
| frameworks/ktor/WriteRouteTest.kt | an over-cap body with NO Content-Length is 413 body_too_large with the configured max_bytes | `write_route::an_over_cap_body_with_no_content_length_is_413_body_too_large_with_the_configured_max_bytes` | The same over-cap body streams without a length header or size hint. It returns 413 `body_too_large` with the configured `max_bytes` and preserves the file bytes. |
| frameworks/ktor/WriteRouteTest.kt | a lying Content-Length under the cap with an actual over-cap body is still 413 body_too_large | `write_route::a_lying_content_length_under_the_cap_with_an_actual_over_cap_body_is_still_413_body_too_large` | The in-process request advertises 100 bytes and delivers cap plus one. The PUT returns 413 `body_too_large` with the configured `max_bytes` and preserves the file bytes. |
| nativeTest/frameworks/ktor/PreviewNativeTest.kt | preview renders a submitted buffer with headings, natively | `preview_native::preview_renders_a_submitted_buffer_with_headings_natively` | The native REST fixture posts the original Markdown to the composed preview route. The response is 200 with nonempty HTML and headings, and its first heading text is `Native Preview`. |

### REST DTO compatibility checks

The three ktor/dto source files are implemented in `rest/preview_dtos.rs`, `rest/rest_dtos.rs` and
`rest/write_dtos.rs`. Response DTOs are encode-only. Kotlin response encode/decode round-trip tests keep their
same encoding inputs; the unused response-decoding half is not applicable. Request decoding stays UTF-16 and
uses the existing RequestDto decoder rather than serde.

`to_wire` and `unsupported_edit_code` return `WriteWireError` for create-only outcomes and invalid immutable
fields. Their Kotlin callers are PageWriteRoutes (PUT mapping and create unsupported-edit mapping); these failures
escape to KtorServer's `exception<Throwable>` handler, which logs the failure and answers the generic 500 envelope.
The error remains typed until the HTTP adapter handles it; the message is preserved.

Additional Rust tests compare 43 distinct JVM-generated response/default/outcome/error cases from
`tests/fixtures/rest-dtos/`, including every PUT branch, retry no-op, unknown-reason fallback, deleted-path
scrubbing, private-cause suppression, candidate ordering, string escaping and signed integer boundaries.
The 315 CreatePageRequest rows in the existing request-decoding corpus now exercise the actual request type.
Tree tests project all domain variants and the synthetic root; HTML tests project the payload and encoded canonical URL.

The explicit-null mutation added `skip_serializing_if = "Option::is_none"` to
CreatedButUnindexedResponse.url. The exact test
`a_created_but_unindexed_201_carries_url_null_no_fabricated_docs_from_the_raw_path` failed because
`tree.get("url").is_some_and(Value::is_null)` was false (0 passed, 1 failed). The attribute was removed by editing;
the same exact test then passed (1 passed, 0 failed).

## Kotlin-compatible text

The Rust-only text helpers are recorded here under their Kotlin package, `protocol/protocol`.

- `kotlin_text::tests::every_power_of_two_text_parses_back_bit_for_bit` computes all 2046 normal
  powers of two, with both signs, in the default run. It checks bit-exact round trips and the JVM
  Double.toString corpus digest `6cf4c7f379812425`, without a TSV or a Java runtime during cargo test.
  `tests/fixtures/PowerOfTwoOracle.java` regenerated that digest on JDK 25. Disabling the fallback
  failed on `7.120236347223044E-307`, which parsed to the preceding double. A second mutation
  kept std shortest text instead of JDK tie-even selection: all round trips passed but the digest failed.
- `double_edges_match_the_jdk` covers minimum subnormals, minimum normal, maximum finite, signed zero,
  notation thresholds and non-finite spellings. Removing the two-digit minimum was previously observed
  red on Double.MIN_VALUE.
- `double_serializer_keeps_raw_number_bytes_and_refuses_non_finite_values` checks raw numbers and
  refuses non-finite values instead of emitting null.
- `instant_precision_offsets_and_extended_years_match_kotlin` covers UTC, grouped fractions,
  pre-epoch values and Kotlin's full year range; `epoch_parts_refuse_invalid_ranges` checks typed errors.
- `jvm_million_doubles_and_extended_instants` always checks deterministic JDK 25 / kotlin-stdlib
  2.4.20 digests for one million random doubles and 10000 full-range instants. The adjacent
  `KotlinTextOracle.java` can emit exact rows for `PLAINBASE_KOTLIN_TEXT_ORACLE`; its extra rows cover
  subnormals, binary exponent boundaries and neighbors, decimal notation edges and instant extremes.

The epoch-parts formatter covers Kotlin's instant range without changing the domain instant type
(`time` is limited to years -9999 through 9999). It validates already-normalized parts rather than
normalizing the arguments as Kotlin's fromEpochSeconds constructor does. Non-finite JSON errors
retain the Kotlin diagnostic's core explanation but omit its partial-output buffer and configuration hint.

### Additional REST boundary checks

`rest::write_dtos::tests::twelve_typed_shared_responses_match_the_jvm_bytes` asserts exactly twelve
independently constructed DTOs against the existing JVM byte oracle. Domain projection remains covered
for the tree and HTML payload, independently of the frontend fixture used as the expected result.

`rest::rest_dtos::tests::folder_page_count_keeps_the_signed_kotlin_int_range_on_the_wire` loads four
fixture counts (Int.MIN_VALUE, -1, 0, Int.MAX_VALUE), projects the domain folder and pins their exact wire
numbers. The old usize field failed at Int.MIN_VALUE. Both domain and wire fields are now i32;
Folder.description and url remain present-null when no value exists.

`search_dtos::tests::embedding_a_search_response_keeps_jvm_score_bytes` asserts one fixture case,
1.0E20, embedded through to_string. Changing it to to_value was observed red: 1e+20 replaced 1.0E20.
A workspace-wide search found no production to_value or json! on a score-carrying DTO. The search
shared-golden test now compares strings, so it also never converts a score-carrying DTO into Value.

## Selected proposal golden suite

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| acceptance/ForeverApiGoldenSuite.kt | PB-PROPOSE-1: propose/get/list/reject + apply/rebase wire shapes are frozen (incl. status/operation vocabularies) | ported | Matches the 20-test floor with the original eight response snapshots (`protocol/protocol.md:43`, `protocol/protocol.md:44`, `protocol/protocol.md:45`, `protocol/protocol.md:46`, `protocol/protocol.md:47`, `protocol/protocol.md:52`, `protocol/protocol.md:53`, `protocol/protocol.md:58`), ten error snapshots (`protocol/protocol.md:48`, `protocol/protocol.md:49`, `protocol/protocol.md:50`, `protocol/protocol.md:51`, `protocol/protocol.md:54`, `protocol/protocol.md:55`, `protocol/protocol.md:56`, `protocol/protocol.md:57`, `protocol/protocol.md:59`, `protocol/protocol.md:60`), and two vocabulary tests (`protocol/protocol.md:61`, `protocol/protocol.md:62`). |

## Rust-only MCP discussion list refusal order

- `discussion_request_parser::tests::mcp_list_refuses_a_missing_root_before_a_bad_query` checks that a string limit
  with no page or root returns `invalid_root` and asks for a root pin. Evaluating the query first returned
  `invalid_query` before the field order was restored.

## Discussion HTTP route cases

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/DiscussionRoutesTest.kt | read-only plus configured false preserves HTTP topology precedence without discussion I/O | `discussion_routes::read_only_plus_configured_false_preserves_http_topology_precedence_without_discussion_i_o` | Lists and detail return empty 200 `read_only_root` envelopes. Preview and purge return 403 `root_not_editable`. Preview leaves audit empty, purge records one denial, and the store and all four read methods (`claim`, `detail`, `root_discussions`, `page_discussions`) have zero calls. Seeded file bytes remain identical to the snapshot taken before fixture construction. |
| frameworks/ktor/DiscussionRoutesTest.kt | page path id wins over a valid query id for list and start | `discussion_routes::page_path_id_wins_over_a_valid_query_id_for_list_and_start` | The conflicting query preserves the path page's list and starts the second discussion there. The other list stays empty and the audit names the path page. |
| frameworks/ktor/DiscussionRoutesTest.kt | discussion detail path id wins over a valid query id | `discussion_routes::discussion_detail_path_id_wins_over_a_valid_query_id` | The 200 detail returns the path discussion despite a different query id. Only the two creates are audited. |
| frameworks/ktor/DiscussionRoutesTest.kt | malformed Content-Type is a JSON 415 before audit | `discussion_routes::malformed_content_type_is_a_json_415_before_audit` | The original malformed media value reaches the HTTP/1 parser over a duplex stream. The status line is 415 and the body has `unsupported_media_type`. Audit and discussion files stay empty. |
| frameworks/ktor/DiscussionRoutesTest.kt | known duplicate discussion ids across roots are ambiguous until pinned | `discussion_routes::known_duplicate_discussion_ids_across_roots_are_ambiguous_until_pinned` | Publishing the copied discussion under `draft` makes the unpinned detail and comment return 409 `ambiguous_discussion_id`. The comment audit names the bare resource, both roots retain their file bytes, and detail pinned to `docs` returns 200. |
| frameworks/ktor/DiscussionRoutesTest.kt | failed detail read and failed indexed facts map to content_unreadable with a short retry | `discussion_routes::failed_detail_read_and_failed_indexed_facts_map_to_content_unreadable_with_a_short_retry` | A failed listing makes pinned detail return 503 `content_unreadable` with `Retry-After: 30`. After the listing is restored, a failed indexed facts row gives the same answer for a comment, records the rooted audit resource, and preserves discussion files. |
| Rust-only | enforced anonymous discussion write returns 401 | `discussion_routes::enforced_anonymous_discussion_write_returns_401` | A credential-free, valid create through builtin extraction and enforced discussion policy returns 401 `unauthorized`, audits one rooted denial, and leaves no discussion files. |
| Rust-only | same-origin discussion write without Host uses the local connector | `discussion_routes::same_origin_discussion_write_uses_local_authority_without_host` | A human session with a valid CSRF token and an Origin matching the request's `LocalAuthority` receives 201 when Host is absent. |
| frameworks/ktor/DiscussionRoutesTest.kt | disabled REST reads preview and eight writes preserve files and the missing-ID audit gate | `discussion_routes::disabled_rest_reads_preview_and_eight_writes_preserve_files_and_the_missing_id_audit_gate` | Pinned reads return 200 `disabled_by_config` without the comment. Unpinned detail is 404, preview is unaudited, and all eight pinned writes give 403 with one denial each. The seven unpinned mutations record unrooted allows before anonymous 404s and denials before read-only agent 403s. Store calls stay at zero and seeded bytes match. |
| frameworks/ktor/DiscussionRoutesTest.kt | body cap and malformed JSON stop before the audited facade | `discussion_routes::body_cap_and_malformed_json_stop_before_the_audited_facade` | An oversized body takes precedence over a malformed root pin. It and malformed JSON leave no DISCUSS audit. An unregistered root matches the frozen 400 JSON and records one unrooted allowed DISCUSS. |
| frameworks/ktor/DiscussionRoutesTest.kt | read-only topology returns unavailable reads without consulting discussion files | `discussion_routes::read_only_topology_returns_unavailable_reads_without_consulting_discussion_files` | Pinned and unpinned reads return 200 with discussions unavailable on the read-only root. Preview and start return 403, with zero observed discussion-store calls and one rooted denial for start. |
| frameworks/ktor/DiscussionRoutesTest.kt | configured body cap wins over valid comment size | `discussion_routes::configured_body_cap_wins_over_valid_comment_size` | The valid `hi` comment's request exceeds the configured 32-byte cap and returns 413 `body_too_large` with `max_bytes: 32`, zero audits and no discussion files. |
| frameworks/ktor/DiscussionRoutesTest.kt | unknown claimant outranks a known holder until a root pin resolves it | `discussion_routes::unknown_claimant_outranks_a_known_holder_until_a_root_pin_resolves_it` | An unavailable alternate root makes an unpinned comment return 503 `root_unavailable` with `Retry-After: 300`, an unrooted allowed audit and unchanged files. The pin allows the comment while its root serves, then returns the same 503 when that root goes down. Both pinned requests audit the rooted resource. |
| frameworks/ktor/DiscussionRoutesTest.kt | enforced anonymous and read-only agent writes audit one denial without touching files | `discussion_routes::enforced_anonymous_and_read_only_agent_writes_audit_one_denial_without_touching_files` | Anonymous GET and POST return 401. The read-only agent reads 200 and receives 403 on POST. There are two rooted `DISCUSS` denials and the discussion directory remains absent. |
| Rust-only | enforced discussion read requires credentials and accepts a read-only token | `discussion_routes::rust_only::enforced_discussion_read_requires_credentials_and_accepts_a_read_only_token` | On the composed built-in auth router, a credential-free detail request returns 401 `unauthorized`. A minted read-only bearer receives 200 with the seeded discussion and comment IDs. Both reads leave audit empty. |

## Read-route assertion helpers

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| Rust-only | Decode a Markdown response using its declared charset | `read_authz_route::markdown_body_text_uses_the_declared_charset` | A response with a quoted UTF-16LE charset decodes accented text and a supplementary character. |
| Rust-only | Read JSON primitive conversions from response tokens | `search_grammar::primitive_conversions_accept_json_strings_and_literals` | Quoted and unquoted primitives expose the same content. The integer conversion accepts `2e1` and rejects `20.0`. |
