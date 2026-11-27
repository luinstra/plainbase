# Ledger: http/mcp

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/` that exercises these schemas or DTOs.
Schema pins below exercise the exported values directly; MCP registration and REST parity require the transport implementation.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpAmbiguousDtoNativeTest.kt` | `ambiguity response preserves its literal wire bytes and round trips` | `mcp::mcp_ambiguous_dtos::tests::ambiguity_response_preserves_its_literal_wire_bytes_and_round_trips` | Same input fields and candidate order, exact JVM wire bytes, and typed round trip. |
| `frameworks/mcp/McpSurfaceTest.kt` | `the tool surface has the seven existing and four discussion tools` | `mcp::mcp_tools::tests::the_tool_surface_has_the_seven_existing_and_four_discussion_tools` | Direct Rust pins of all eleven names, twelve absent names and seven original schemas. The schema expected values are the Kotlin test's frozen literals, copied verbatim and compared as JSON values, not the oracle fixture. Actual listTools registration is deferred until PlainbaseMcpServer/McpMount and the MCP harness are ported. |
| `frameworks/mcp/McpSurfaceTest.kt` | `the six read/list/get tools are BYTE-identical to their REST endpoints (same fixture + input)` | deferred | Requires PlainbaseMcpServer, REST routes and McpHarness, outside the assigned files and currently stubs. |
| `frameworks/mcp/McpSurfaceTest.kt` | `propose_change is STRUCTURAL parity with POST /api/v1/changes (all fields except the freshly minted id)` | deferred | Requires MCP/REST handlers, proposal persistence and McpHarness. |
| `frameworks/mcp/McpSurfaceTest.kt` | `proposed_content round-trips as UTF-8 bytes (no base64): multi-byte content stores verbatim` | deferred | Requires the MCP proposal handler, persistence and McpHarness. |
| `frameworks/mcp/McpSurfaceTest.kt` | `page tools reject missing, non-string, and non-canonical ids with the frozen invalid_page_id envelope` | deferred | Requires the MCP page handlers and McpHarness. Schemas only advertise inputs and do not validate requests. |
| `frameworks/mcp/McpSurfaceTest.kt` | `get_change distinguishes malformed ids from well-formed unknown ids` | deferred | Requires the MCP get_change handler, persistence and McpHarness. |
| `frameworks/mcp/McpSurfaceTest.kt` | `propose_change maps malformed argument shapes and stale bases to stable client errors` | deferred | Requires the MCP proposal handler, shared request parser, persistence and McpHarness. |
| `frameworks/mcp/McpSurfaceTest.kt` | `propose parser precedence stays identical through real REST and MCP adapters` | deferred | Requires the shared proposal parser, both transport adapters and McpHarness. |
| `frameworks/mcp/McpSurfaceTest.kt` | `excluded create proposals keep the invalid-request code with an accurate REST and MCP message` | deferred | Requires both proposal handlers, shared request parser, persistence and McpHarness. |
| `frameworks/mcp/McpSurfaceTest.kt` | `DNS-rebinding: an SSE GET with an Origin outside the allowlist does NOT succeed` | deferred | Requires McpMount's Origin admission, an SSE transport and McpHarness. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should advertise bounded closed discussion schemas over listTools` | `mcp::mcp_tools::tests::should_advertise_bounded_closed_discussion_schemas_over_list_tools` | The Kotlin test's literal assertions, one for one: list_discussions property keys and limit bounds, the four required lists, three anchor alternatives with additionalProperties false and the block_start minimum. Actual listTools registration is deferred until the MCP transport and harness are ported. |
| `frameworks/mcp/McpRootPinTest.kt` | `a FAKE-ambiguous bare read answers the ambiguous_page_id body with one candidate per holding root` | deferred | Asserts the DTO's flat retry candidate shape through the unported MCP server, guarded read handler and McpHarness. The independent DTO wire pin is ported above. |
| `frameworks/mcp/McpRootPinTest.kt` | `a bare read with a LIVE claimant AND a foreign TOMBSTONE -> ambiguous_page_id with the STATUS-NEUTRAL retired note, no 410` | deferred | Requires the MCP ambiguity handler, live/tombstone resolution and McpHarness to populate the DTO. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should carry authorized page and discussion candidates and honor retry pins` | deferred | Requires MCP discussion handlers, authorization, persistence and McpHarness to populate the DTO and exercise retry pins. |

Rust-only coverage: `every_schema_and_description_matches_jvm_bytes_in_inventory_order` compares all eleven schemas and descriptions byte for byte to a JVM oracle that encodes each `McpTools.kt` `ToolSchema` with the SDK's `McpJson` (`explicitNulls = false`), the encoder its SSE transport uses for `tools/list`, so null `$schema` and `$defs` are omitted. It pins insertion order, enum order, anchor alternatives and 64-bit bounds. It is the only test that reads `schemas.tsv`. The fixtures live under `crates/plainbase-http/tests/fixtures/mcp/`; regenerate with its `regenerate.sh` using cached Kotlin dependencies and JDK 25, without Gradle.

## Tool result containment

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpErrorContainmentTest.kt` | `toolResult contains a thrown sentinel with the frozen internal error bytes` | `mcp::plainbase_mcp_server::tests::tool_result_contains_a_thrown_sentinel_with_the_frozen_internal_error_bytes` | The direct result helper catches the same sentinel and returns one text item with the exact error bytes and `isError` set. |
| `frameworks/mcp/McpServerEnforcedTest.kt` | `READ_ONLY agent: the read tools SUCCEED but propose_change is FORBIDDEN` | [`mcp_handler::read_only_agent_propose_change_is_forbidden`](../../crates/plainbase-testkit/tests/mcp_handler.rs) | The proposal assertion dispatches a valid edit from a persisted `READ_ONLY` agent through the handler with enforcement enabled. It checks `isError` and the returned `forbidden` code and message. The read assertions and HTTP transport belong to `mcp-mount`. |

Rust-only handler checks compare the Kotlin tool error text for policy and topology denials, unavailable roots,
unverified absence, flat page ambiguity, discussion read failures and refusals, and generic service failures.
The ambiguity test preserves the captured root order and fails when the retry body is replaced by an error envelope.

[`mcp_handler::unsupported_method_errors_match_the_four_kotlin_captures`](../../crates/plainbase-testkit/tests/mcp_handler.rs)
dispatches all four captured requests through rmcp and the installed `PlainbaseMcpServer` overrides, then compares each
returned JSON-RPC error with its fixture row.
