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

The following downstream tests use the tree but also assert request grammar, validation or typed
refusals. They cannot run completely until the pr-request-parser job ports `DiscussionRequestParser` and
its request/error DTOs. They are recorded here rather than claiming the tree-only checks port them.
No Kotlin test was modified. No Kotlin test was classified as not applicable.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject structural fields before selection size | deferred | Requires unported DiscussionRequestParser.start and DiscussionRequestInvalid |
| frameworks/protocol/DiscussionRequestParserTest.kt | should parse one effective JSON value and preserve comment bytes | deferred | Requires unported DiscussionRequestParser.start and request DTOs; duplicate-key order and string bytes independently covered by the JVM corpus |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject an already decoded deeply nested tree with a typed refusal | deferred | Requires unported DiscussionRequestParser.validUnicode and DiscussionRequestInvalid |
| frameworks/protocol/DiscussionRequestParserTest.kt | should count only JSON containers outside quoted strings | deferred | Requires unported DiscussionRequestParser.requireSafeJsonNesting and typed refusal |
| frameworks/protocol/DiscussionRequestParserTest.kt | should accept only exact anchor forms and bounded decimal offsets | deferred | Requires unported DiscussionRequestParser.preview and request DTOs; raw numeric content retained by JsonTree::Literal |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject client commit and stored capture fields | deferred | Requires unported DiscussionRequestParser.start and typed refusal |
| frameworks/protocol/DiscussionRequestParserTest.kt | should enforce comment byte bounds without altering content | deferred | Requires unported DiscussionRequestParser.body and comment validation |
| frameworks/protocol/DiscussionRequestParserTest.kt | should parse IDs, cursors and query limits with strict token grammar | deferred | Requires unported DiscussionRequestParser query methods and typed refusal |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject wrong field types hashes and anchor shapes | deferred | Requires unported DiscussionRequestParser.start, reattach and empty |
| frameworks/protocol/DiscussionRequestParserTest.kt | should enforce quote UTF-8 bytes and preserve paired surrogate text | deferred | Requires unported DiscussionRequestParser.preview, body and validUnicode; pair decoding and lone-surrogate retention independently covered by the Rust tree test |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject malformed canonical IDs and query duplicates | deferred | Requires unported DiscussionRequestParser ID/query methods |
| frameworks/protocol/DiscussionRequestParserTest.kt | should select MCP list mode and enforce required strings and query types | deferred | Requires unported DiscussionRequestParser.mcpList and request DTOs |
| frameworks/protocol/DiscussionRequestParserTest.kt | should preflight MCP Unicode depth and serialized byte cap before field grammar | deferred | Requires unported DiscussionRequestParser.mcpPreflight and typed 413 refusal; Rust exponent test pins serialized length using 100.0 |
| frameworks/protocol/DiscussionRequestParserTest.kt | should accept only four closed MCP argument forms | deferred | Requires unported DiscussionRequestParser.mcpStart and mcpComment and request DTOs |
| nativeTest/frameworks/protocol/DiscussionRequestUnicodeNativeTest.kt | escaped lone surrogates are refused and pairs retain UTF-8 bytes | deferred | Requires unported DiscussionRequestParser.validUnicode and body; Rust tree test retains all three lone-surrogate inputs and verifies four-byte pairs |
| nativeTest/frameworks/protocol/DiscussionRequestUnicodeNativeTest.kt | MCP preflight validates decoded Unicode and depth before byte cap | deferred | Requires unported DiscussionRequestParser.mcpPreflight and typed refusal ordering |
