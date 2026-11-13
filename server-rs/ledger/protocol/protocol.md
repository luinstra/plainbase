# Ledger: protocol/protocol

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/` that was assessed for pr-errors.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.
Test names are verbatim, with em dash punctuation represented by a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/WireTypeGoldenTest.kt | treeResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | pageResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | pageHtmlResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | errorEnvelope matches the shared wire golden | `error_dtos::tests::error_envelope_matches_the_shared_wire_golden` | Ported with the same DTO values and committed shared frontend fixture. |
| frameworks/ktor/WireTypeGoldenTest.kt | searchResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | writtenResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | writtenButUnindexedResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | degradedToProposalResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | writeConflictEnvelope matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | writeConflictEnvelopeDeleted matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | unsupportedEditEnvelope matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | bodyTooLargeEnvelope matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | pageExistsEnvelope matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | createdResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | createdButUnindexedResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | previewResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | historyResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | diffResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | sessionResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | tokenListResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | createdTokenResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | auditListResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | roleListResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | userListResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | listChangesResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | changeDetail matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | applyResultResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | conflictedResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | rebasedResponse matches the shared wire golden | deferred | Needs unported protocol DTOs assigned to pr-dtos, pr-search-dtos or later write/auth/tree DTO jobs. |
| frameworks/ktor/WireTypeGoldenTest.kt | createPageRequest carries the client's declared root (multi-root C4) and defaults its other optionals | deferred | Needs unported CreatePageRequest (write DTO job). |
| frameworks/ktor/WireTypeGoldenTest.kt | an omitted root does NOT decode - a create must SAY where the bytes land, and never be read as 'main' | deferred | Needs unported CreatePageRequest; required-root decoding belongs to the write DTO job. |
| frameworks/ktor/WireTypeGoldenTest.kt | rejectChangeRequest decodes with the omitted comment null | deferred | Needs unported RejectChangeRequest (proposal REST DTO job). |
| frameworks/ktor/WireTypeGoldenTest.kt | the fixture's key set equals the covered-entry set : 31 entries, none silently skipped | deferred | Full 31-entry coverage needs the other 28 response shapes and two request DTOs; this job ports the errorEnvelope assertion. |
| frameworks/ktor/WireTypeGoldenTest.kt | discussion tree setting is optional default-omitted and false round-trips | deferred | Needs unported RootTreeDto and TreeNodeDto; per-field EncodeDefault override belongs to the tree DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | propose-edit-pending.json : a 201 ProposeChangeResponse (edit) | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | propose-create-pending.json : a 201 ProposeChangeResponse (create) | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | change-detail.json : a get_change ChangeDetail (all fields, decision fields null while pending) | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | list-changes.json : a list_changes wrapper object {proposals:[…]} | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | reject-rejected.json : a 200 reject ChangeDetail (status REJECTED, decision fields populated) | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | error-invalid-propose-request.json : the 400 invalid_propose_request envelope | `error_dtos::tests::error_invalid_propose_request_json_the_400_invalid_propose_request_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | error-stale-base.json : the 400 stale_base envelope | `error_dtos::tests::error_stale_base_json_the_400_stale_base_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | error-not-pending.json : the 409 not_pending envelope | `error_dtos::tests::error_not_pending_json_the_409_not_pending_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | error-not-found.json : the 404 not_found envelope (reuses ErrorCodes.NOT_FOUND) | `error_dtos::tests::error_not_found_json_the_404_not_found_envelope_reuses_error_codes_not_found` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-applied.json : a 200 ApplyResultResponse (no warnings) | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-conflicted.json : a 409 ConflictedResponse (code=conflicted + current_hash) | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-not-pending.json : the 409 not_pending envelope (the double-approve loser / already-terminal) | `error_dtos::tests::apply_not_pending_json_the_409_not_pending_envelope_the_double_approve_loser_already_terminal` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-failed.json : the 422 apply_failed envelope (STABLE 'unreadable' message, no raw cause) | `error_dtos::tests::apply_failed_json_the_422_apply_failed_envelope_stable_unreadable_message_no_raw_cause` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | apply-not-found.json : the 404 not_found envelope (apply of an unknown id) | `error_dtos::tests::apply_not_found_json_the_404_not_found_envelope_apply_of_an_unknown_id` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | invalid-create-content.json : the 400 invalid_create_content envelope (a create blob the patcher refused) | `error_dtos::tests::invalid_create_content_json_the_400_invalid_create_content_envelope_a_create_blob_the_patcher_refused` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-pending.json : a 200 RebasedResponse (status=PENDING, re-pinned base + recomputed diff) | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-not-conflicted.json : the 409 not_conflicted envelope | `error_dtos::tests::rebase_not_conflicted_json_the_409_not_conflicted_envelope` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-gone.json : the 422 apply_failed envelope for a deleted rebase target | `error_dtos::tests::rebase_gone_json_the_422_apply_failed_envelope_for_a_deleted_rebase_target` | Ported with identical code/message and the committed REST golden; encoded bytes are also pinned separately against the JVM serializer. |
| frameworks/ktor/ProposalGoldenTest.kt | the status string set is the frozen append-only six | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/ProposalGoldenTest.kt | operation casing round-trips wire <-> domain <-> wire for BOTH edit and create | deferred | Needs unported proposal request/response DTOs or ProposalStatusWire/ProposalOperationWire, assigned to pr-dtos or the later proposal REST DTO job. |
| frameworks/ktor/WriteGoldenTest.kt | a created-but-unindexed 201 carries url:null (no fabricated /docs/… from the raw path) | deferred | Pins RestJson's present-null encoding through the unported CreatedButUnindexedResponse (write DTO job). |
| frameworks/ktor/ReadAuthzRouteTest.kt | get_page_metadata happy path: id/path/url/permalink/content_hash/commit/title/headings, headings document order | deferred | Its present `commit` key relies on RestJson's explicit nulls, but it runs through the real metadata route and index harness (http). |
| frameworks/ktor/WriteGoldenTest.kt | the drift reason enum is EXACTLY {content_changed, page_moved, page_deleted}; id_changed is NOT a member | `write_conflict_reason::tests::the_drift_reason_enum_is_exactly_content_changed_page_moved_page_deleted_id_changed_is_not_a_member` | Ported with identical set membership and forbidden reason. |
| nativeTest/frameworks/protocol/ProposeCommandParserNativeTest.kt | canonical id grammar accepts uppercase hyphenated and rejects compact malformed forms | `canonical_ids::tests::canonical_id_grammar_accepts_uppercase_hyphenated_and_rejects_compact_malformed_forms` | Ported with the identical uppercase, compact and malformed inputs, including shared matcher identity. |
| nativeTest/frameworks/protocol/ProposeCommandParserNativeTest.kt | command parsing preserves compact ids roots paths precedence and UTF-8 bytes | deferred | Needs unported ProposeChangeRequest and parseProposeCommand, assigned to pr-dtos; the separate canonical grammar test is ported here. |
| frameworks/ktor/RestGoldenTest.kt | error envelopes match the frozen goldens (§A4 codes; regex decides 400-vs-404, never JDK leniency) | deferred | Needs the real HTTP routes and goldenTest harness; route rows are assigned to http. |
| frameworks/ktor/RestGoldenTest.kt | an UPPERCASE {id} path parameter resolves to the same page; the response carries lowercase | deferred | Needs real HTTP route resolution and seeded page harness; canonical uppercase acceptance is pinned separately in this job. |
| frameworks/mcp/McpSurfaceTest.kt | propose_change is STRUCTURAL parity with POST /api/v1/changes (all fields except the freshly minted id) | deferred | Canonical proposal shape assertion runs through real MCP and HTTP adapters plus unported proposal DTOs. |
| frameworks/mcp/McpSurfaceTest.kt | page tools reject missing, non-string, and non-canonical ids with the frozen invalid_page_id envelope | deferred | Needs unported real MCP adapter and transport harness. |
| frameworks/mcp/McpSurfaceTest.kt | get_change distinguishes malformed ids from well-formed unknown ids | deferred | Needs unported real MCP adapter and transport harness. |
| ChokePointArchitectureTest.kt | the scan sees every expected file in every registered root | not applicable | Inventory scanner explicitly lists the Kotlin protocol filenames; checks Kotlin source layout, not Rust behavior. |
| ChokePointArchitectureTest.kt | no route-facing source references a raw mutator type, facade impl, or grant mint | not applicable | Checks Kotlin imports through a source scanner, including listed protocol files; Rust privacy/architecture belongs to the coordinator. |

Rust-only checks: the full current Kotlin error vocabulary; non-null required fields and strict unknown-field refusal;
JVM compact bytes, declaration order and escaping (all 32 controls, quotes, slashes, backslashes, non-ASCII and supplementary
characters); explicit nulls and encoded defaults; ordered conflict-set iteration; whole-string ASCII/version-agnostic ID
boundaries; and all 4,608 single-ASCII-character canonical ID mutations (708 accepted by the JVM regex).

RestJson is a serde convention, as required by the protocol package plan, rather than a wrapper API. The Java oracle used
kotlinx.serialization 1.11.0 and compiled ErrorEnvelope/ErrorBody/RestJson from the main checkout. The two DTO declarations
and RestJson source match this worktree; the compiled ErrorCodes lacks five later constants, so all 60 constants are
checked against this worktree's Kotlin source instead. No Gradle or HTTP/MCP harness was run.

The JVM oracle also decoded `{}` through the compiled nullable-default RejectChangeRequest serializer and re-encoded
`{"comment":null}`. A test-only serializer probe in rest_json.rs pins these same bytes without claiming the unported
RejectChangeRequest production DTO is available.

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
McpDiscussionTest runs through the MCP transport and the guarded facade; the three tests below assert parser
output and wait on the MCP unit. Its other tests assert facade, policy and session behavior and are not listed.
DiscussionRoutesTest runs through the Ktor discussion routes; the six tests below assert refusals or body text the
parser produces and wait on the http unit. Its other tests assert routing, policy, facade behavior or the route's own
body-size and malformed-JSON checks and are not listed.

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
| frameworks/mcp/McpDiscussionTest.kt | should store the last decoded duplicate body through the MCP parser and guarded facade | deferred | Needs the real McpHarness and guarded discussion facade; the parser half (last duplicate body wins) is pinned by `should_parse_one_effective_json_value_and_preserve_comment_bytes`. |
| frameworks/mcp/McpDiscussionTest.kt | should cap all four decoded argument objects before facade entry | deferred | Needs the real MCP adapter, which must hand raw argument text to the tree reader; the 413 measurement is pinned by the JVM oracle corpus. |
| frameworks/mcp/McpDiscussionTest.kt | should reject invalid optional fields and client commit before the facade | deferred | Needs the real MCP adapter and transport harness; every listed refusal code is also produced by the parser tests here. |
| frameworks/ktor/DiscussionRoutesTest.kt | deep arrays return invalid_request_body before audit or files | deferred | Needs the unported Ktor discussion routes (`plainbase-http` `routes/discussion_routes.rs` is still a stub), MultiRootRestHarness and DiscussionHttpFixture; the raw-text nesting refusal is pinned by `should_count_only_json_containers_outside_quoted_strings`. |
| frameworks/ktor/DiscussionRoutesTest.kt | deep objects return invalid_request_body before audit or files | deferred | Needs the unported Ktor discussion routes, MultiRootRestHarness and DiscussionHttpFixture; the raw-text nesting refusal is pinned by `should_count_only_json_containers_outside_quoted_strings`. |
| frameworks/ktor/DiscussionRoutesTest.kt | JSON delimiters escapes and duplicate body fields retain the final string | deferred | Needs the unported Ktor discussion routes, MultiRootRestHarness and DiscussionHttpFixture; the last duplicate body wins in `should_parse_one_effective_json_value_and_preserve_comment_bytes`. |
| frameworks/ktor/DiscussionRoutesTest.kt | discussion path id wins over query id for comment and malformed paths remain invalid | deferred | Needs the unported Ktor discussion routes, MultiRootRestHarness and DiscussionHttpFixture; the malformed discussion id refusal is pinned by `should_reject_malformed_canonical_ids_and_query_duplicates`. |
| frameworks/ktor/DiscussionRoutesTest.kt | unknown discussion and comment targets refuse with precise codes before mutation | deferred | Needs the unported Ktor discussion routes, MultiRootRestHarness and DiscussionHttpFixture; its malformed comment id reaches `comment_id`, which no parser-level test exercises. |
| frameworks/ktor/DiscussionRoutesTest.kt | POST extraction and preflight refuse before gate or file access | deferred | Needs the unported Ktor discussion routes, MultiRootRestHarness and DiscussionHttpFixture; the parser refusals it reaches (extra field, escaped lone surrogate, oversized quote, oversized comment) are produced by the parser tests here. |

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
