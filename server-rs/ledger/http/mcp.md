# Ledger: http/mcp

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/` that exercises these schemas or DTOs.
The schema pins cover exported values directly. The surface and discussion integration targets exercise registered schemas and REST byte parity through the composed HTTP module.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpAmbiguousDtoNativeTest.kt` | `ambiguity response preserves its literal wire bytes and round trips` | `mcp::mcp_ambiguous_dtos::tests::ambiguity_response_preserves_its_literal_wire_bytes_and_round_trips` | Same input fields and candidate order, exact JVM wire bytes, and typed round trip. |
| `frameworks/mcp/McpSurfaceTest.kt` | `the tool surface has the seven existing and four discussion tools` | `mcp_surface::the_tool_surface_has_the_seven_existing_and_four_discussion_tools` | Authenticated `tools/list` over the composed mount compares eleven registered names, twelve absent names, and the seven original decoded input schemas against the frozen fixtures with the Kotlin SDK defaults and nullable fields. The direct `mcp_tools` schema pins also remain. |
| `frameworks/mcp/McpSurfaceTest.kt` | `the six read/list/get tools are BYTE-identical to their REST endpoints (same fixture + input)` | `mcp_surface::the_six_read_list_get_tools_are_byte_identical_to_their_rest_endpoints_same_fixture_input` | Seeds one proposal before the paired calls. Search for `Doc`, three page reads, proposal list, and proposal detail compare unmodified MCP text with REST body bytes. |
| `frameworks/mcp/McpSurfaceTest.kt` | `propose_change is STRUCTURAL parity with POST /api/v1/changes (all fields except the freshly minted id)` | `mcp_surface::propose_change_is_structural_parity_with_post_api_v1_changes_all_fields_except_the_freshly_minted_id` | The same edit yields equal decoded status and unified diff fields, distinct string proposal IDs, and a canonical MCP ID. |
| `frameworks/mcp/McpSurfaceTest.kt` | `proposed_content round-trips as UTF-8 bytes (no base64): multi-byte content stores verbatim` | `mcp_surface::proposed_content_round_trips_as_utf_8_bytes_no_base64_multi_byte_content_stores_verbatim` | A successful edit carrying an emoji and Japanese text stores exactly the original Markdown bytes. |
| `frameworks/mcp/McpSurfaceTest.kt` | `page tools reject missing, non-string, and non-canonical ids with the frozen invalid_page_id envelope` | `mcp_surface::page_tools_reject_missing_non_string_and_non_canonical_ids_with_the_frozen_invalid_page_id_envelope` | Each of the three page tools rejects absent, numeric, and `not-a-uuid` IDs with a tool error containing `invalid_page_id`. |
| `frameworks/mcp/McpSurfaceTest.kt` | `get_change distinguishes malformed ids from well-formed unknown ids` | `mcp_surface::get_change_distinguishes_malformed_ids_from_well_formed_unknown_ids` | The same three malformed inputs give `invalid_propose_request`. A canonical UUID without a proposal gives `not_found`. All four are tool errors. |
| `frameworks/mcp/McpSurfaceTest.kt` | `propose_change maps malformed argument shapes and stale bases to stable client errors` | `mcp_surface::propose_change_maps_malformed_argument_shapes_and_stale_bases_to_stable_client_errors` | Absent, numeric, and `delete` operations give `invalid_propose_request`. An edit of the seeded page against the all-zero hash gives `stale_base`. |
| `frameworks/mcp/McpSurfaceTest.kt` | `propose parser precedence stays identical through real REST and MCP adapters` | `mcp_surface::propose_parser_precedence_stays_identical_through_real_rest_and_mcp_adapters` | Both adapters return the exact content-first refusal for a blank edit and the exact unknown-root-first refusal for `ghost` with `../escape.md`. MCP marks both as tool errors. |
| `frameworks/mcp/McpSurfaceTest.kt` | `excluded create proposals keep the invalid-request code with an accurate REST and MCP message` | `mcp_surface::excluded_create_proposals_keep_the_invalid_request_code_with_an_accurate_rest_and_mcp_message` | Both adapters return the literal `invalid_propose_request` envelope and content-policy message for `private/new.md`. MCP marks the error and no proposal row exists. |
| `frameworks/mcp/McpSurfaceTest.kt` | `DNS-rebinding: an SSE GET with an Origin outside the allowlist does NOT succeed` | deferred socket execution to the coordinator, `mcp_surface::dns_rebinding_an_sse_get_with_an_origin_outside_the_allowlist_does_not_succeed` | The port sends a raw authenticated GET with `http://evil.example.com` and requires a non-success status. The coordinator owns socket-backed verification. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should advertise bounded closed discussion schemas over listTools` | `mcp_discussion::should_advertise_bounded_closed_discussion_schemas_over_list_tools` | An authenticated `tools/list` asserts the list properties, the four ordered required lists, and the three anchor alternatives. The bounds, closed flags, and minimum block offset use primitive text. The direct schema pin in `mcp_tools` also remains. |
| `frameworks/mcp/McpRootPinTest.kt` | `a FAKE-ambiguous bare read answers the ambiguous_page_id body with one candidate per holding root` | `mcp_root_pin::a_fake_ambiguous_bare_read_answers_the_ambiguous_page_id_body_with_one_candidate_per_holding_root` | Two synthetic live claimants give a tool error with top-level code and page ID, candidates in `docs`, `notes` order, and a message naming the root retry. Retrying with `docs` succeeds. |
| `frameworks/mcp/McpRootPinTest.kt` | `a bare read with a LIVE claimant AND a foreign TOMBSTONE -> ambiguous_page_id with the STATUS-NEUTRAL retired note, no 410` | `mcp_root_pin::a_bare_read_with_a_live_claimant_and_a_foreign_tombstone_ambiguous_page_id_with_the_status_neutral_retired_note_no_410` | Live `docs` and retired `notes` give the same ordered candidates and exactly four top-level keys. The message contains `some candidate roots have retired this id` and omits `410`. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should carry authorized page and discussion candidates and honor retry pins` | `mcp_discussion::should_carry_authorized_page_and_discussion_candidates_and_honor_retry_pins` | The guarded tools return ordered `docs`, `other` candidates for bare IDs, honor explicit pins, and audit the bare and pinned resources. Under stateless revocation, all four retries return HTTP 401 before facade entry, with no candidates or extra audit rows. |

Rust-only coverage under R5-A7. `mcp_surface::rust_only::disallowed_origin_returns_403_with_the_origin_refusal_message` sends the authenticated GET through the composed router and pins HTTP 403 and the Origin refusal message.

`mcp_surface::rust_only::tool_schema_defaults_match_explicit_nulls_and_object_type` checks that omitted nullable fields and type decode like explicit nulls and `"object"`.

Rust-only coverage: `every_schema_and_description_matches_jvm_bytes_in_inventory_order` compares all eleven schemas and descriptions byte for byte to a JVM oracle that encodes each `McpTools.kt` `ToolSchema` with the SDK's `McpJson` (`explicitNulls = false`), the encoder its SSE transport uses for `tools/list`, so null `$schema` and `$defs` are omitted. It pins insertion order, enum order, anchor alternatives and 64-bit bounds. It is the only test that reads `schemas.tsv`. The fixtures live under `crates/plainbase-http/tests/fixtures/mcp/`; regenerate with its `regenerate.sh` using cached Kotlin dependencies and JDK 25, without Gradle.

## Tool result containment

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpErrorContainmentTest.kt` | `toolResult contains a thrown sentinel with the frozen internal error bytes` | `mcp::plainbase_mcp_server::tests::tool_result_contains_a_thrown_sentinel_with_the_frozen_internal_error_bytes` | The direct result helper catches the same sentinel and returns one text item with the exact error bytes and `isError` set. |
| `frameworks/mcp/McpServerEnforcedTest.kt` | `READ_ONLY agent: the read tools SUCCEED but propose_change is FORBIDDEN` | [`mcp_server_enforced::read_only_agent_the_read_tools_succeed_but_propose_change_is_forbidden`](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs), pending socket execution; [`mcp_handler::read_only_agent_propose_change_is_forbidden`](../../crates/plainbase-testkit/tests/mcp_handler.rs) | The enforced HTTP test calls the five original read tools and submits the same edit with a persisted `READ_ONLY` bearer. It checks success for every read and `isError` with `forbidden` for the edit. The handler-level proposal check passed. The coordinator owns the HTTP rerun because the macOS sandbox denies the bind. |

Rust-only handler checks compare the Kotlin tool error text for policy and topology denials, unavailable roots,
unverified absence, flat page ambiguity, discussion read failures and refusals, and generic service failures.
The ambiguity test preserves the captured root order and fails when the retry body is replaced by an error envelope.

[`mcp_handler::unsupported_method_errors_match_the_four_kotlin_captures`](../../crates/plainbase-testkit/tests/mcp_handler.rs)
dispatches all four captured requests through rmcp and the installed `PlainbaseMcpServer` overrides, then compares each
returned JSON-RPC error with its fixture row.

## HTTP tool result containment

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpErrorContainmentTest.kt` | `list_changes recovers after one repository failure and checks revocation before repository access` | [`mcp_error_containment::list_changes_recovers_after_one_repository_failure_and_checks_revocation_before_repository_access`](../../crates/plainbase-testkit/tests/mcp_error_containment.rs), pending execution | Three stateless POSTs with the same bearer and tool input assert the exact internal error and empty recovery result at repository call counts one and two. Revoking the bearer yields HTTP 401 with the generic authentication response before any further repository access. The coordinator owns the pending socket run because the macOS sandbox denies the bind. |

- `mcp_error_containment::rust_only::revoked_bearer_leaves_the_repository_failure_armed` checks through the mounted router that a revoked list request leaves the failure probe armed.

## Enforced MCP mount

The coordinator owns the pending socket runs because the macOS sandbox denies the loopback bind.
The [PROPOSE-agent row](../domain/service.md#round-6-u5) lives with the proposal service tests.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpServerEnforcedTest.kt` | `no bearer → the SSE GET is 401 BEFORE the stream opens` | [`mcp_server_enforced::no_bearer_the_sse_get_is_401_before_the_stream_opens`](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs), pending socket execution | The same unauthenticated raw GET expects HTTP 401 from the agent gate. |
| `frameworks/mcp/McpServerEnforcedTest.kt` | `a pb_-shaped but unknown bearer → 401 (resolves to Anonymous upstream → non-Agent)` | [`mcp_server_enforced::a_pb_shaped_but_unknown_bearer_401_resolves_to_anonymous_upstream_non_agent`](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs), pending socket execution | The raw GET uses the same unknown token with the `pb_` prefix, fixed id and 43-character secret. It expects HTTP 401. |
| `frameworks/mcp/McpServerEnforcedTest.kt` | `insecure transport → the agent-only extraction refuses before the secret is touched (the gate maps it to 421)` | [`mcp_server_enforced::insecure_transport_the_agent_only_extraction_refuses_before_the_secret_is_touched_the_gate_maps_it_to_421`](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs) | The same non-loopback peer, token, absent cookie and disabled human auth produce `InsecureTransportRefused` in the shared extractor. |
| `frameworks/mcp/McpServerEnforcedTest.kt` | ``a READ-ONLY ROOT denies propose_change with the SHARED `root_not_editable` code - one vocabulary across surfaces`` | [`mcp_server_enforced::a_read_only_root_denies_propose_change_with_the_shared_root_not_editable_code_one_vocabulary_across_surfaces`](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs), pending socket execution | The same PROPOSE bearer reads from a non-editable root and submits the original edit. The tool failure carries the shared `root_not_editable` code. |
| `frameworks/mcp/McpServerEnforcedTest.kt` | `existence-non-leak (via revocation): a known and an unknown read both return the IDENTICAL forbidden error` | [`mcp_server_enforced::existence_non_leak_via_revocation_a_known_and_an_unknown_read_both_return_the_identical_forbidden_error`](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs), pending socket execution | After a successful list and revocation, POSTs for the same known and unknown ids expect identical authentication bodies and HTTP 401 before handler creation, per R5-A4. |
| `frameworks/mcp/McpServerEnforcedTest.kt` | `revocation mid-session → the next propose_change is denied (the facade re-reads modeOf live)` | [`mcp_server_enforced::revocation_mid_session_the_next_propose_change_is_denied_the_facade_re_reads_mode_of_live`](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs), pending socket execution | After a successful list and revocation, the same edit expects HTTP 401 before handler creation, per R5-A4. |

- `mcp_server_enforced::rust_only::revoked_bearer_does_not_persist_a_proposal` checks through the mounted router that a revoked edit request leaves the proposal store empty.

## MCP authority and secure transport

The Rust-only [authority tests](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs) replay all 17
captured Kotlin Host and Origin decisions against the production mount. They compare status, content type,
exact refusal bytes and persisted token-stamp counts. The admitted GET rows check the Streamable HTTP
migration envelope after one stamp. The rmcp Host syntax case returns its plain-text 400 after one stamp.
The insecure peer cases return the captured 421 for an allowed Host and 403 for a disallowed Host, with no
stamp in either case. A stored token decoding failure yields 500 through the secure control, establishing
that the insecure 421 stops before lookup. All 12 tests passed through the router in process.

- `mcp_server_enforced::rust_only::authority::allowed_host_admits_with_or_without_a_port`
- `mcp_server_enforced::rust_only::authority::allowed_host_is_case_insensitive`
- `mcp_server_enforced::rust_only::authority::unlisted_ipv6_host_is_refused_with_or_without_a_port`
- `mcp_server_enforced::rust_only::authority::malformed_and_non_utf8_hosts_are_refused`
- `mcp_server_enforced::rust_only::authority::missing_host_requires_an_allowed_uri_authority`
- `mcp_server_enforced::rust_only::authority::disallowed_host_is_refused_before_origin_is_checked`
- `mcp_server_enforced::rust_only::authority::missing_origin_is_allowed`
- `mcp_server_enforced::rust_only::authority::null_origin_is_refused_as_unparseable`
- `mcp_server_enforced::rust_only::authority::allowed_origin_admits_with_default_port_explicit_port_or_trailing_slash`
- `mcp_server_enforced::rust_only::authority::disallowed_origin_is_refused_before_authentication`
- `mcp_server_enforced::rust_only::authority::rmcp_rejects_host_syntax_after_the_outer_check_and_one_stamp`
- `mcp_server_enforced::rust_only::authority::insecure_transport_answers_421_before_credential_lookup`

## MCP method and agent gate

The 12 Rust-only [method gate tests](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs) extend
the mount coverage for `McpMount.kt:63-107`. A revoked DELETE returns the exact 401 envelope with zero
stamps. Admitted DELETE, PUT and PATCH return rmcp's 405 bytes and `Allow: POST` after one stamp each.
An admitted event-stream GET without a protocol header returns the REST 404 with the Streamable HTTP
documentation pointer. The three named versions and the GET without an event-stream Accept return 405.
All five admitted GETs stamp once.

The bearer-less, valid human session cookie and revoked bearer cases each exercise both GET and a POST
calling `list_changes`. Every response is the same 401 envelope, with zero stamps and no tool handler
constructed. All 15 requests passed through the production router in process.

- `mcp_server_enforced::rust_only::method_gate::delete_with_revoked_bearer_is_unauthorized`
- `mcp_server_enforced::rust_only::method_gate::delete_with_valid_bearer_is_method_not_allowed_after_one_stamp`
- `mcp_server_enforced::rust_only::method_gate::put_with_valid_bearer_is_method_not_allowed`
- `mcp_server_enforced::rust_only::method_gate::patch_with_valid_bearer_is_method_not_allowed`
- `mcp_server_enforced::rust_only::method_gate::headerless_event_stream_get_points_to_streamable_http`
- `mcp_server_enforced::rust_only::method_gate::event_stream_get_at_2025_06_18_is_method_not_allowed`
- `mcp_server_enforced::rust_only::method_gate::event_stream_get_at_2025_11_25_is_method_not_allowed`
- `mcp_server_enforced::rust_only::method_gate::event_stream_get_at_2026_07_28_is_method_not_allowed`
- `mcp_server_enforced::rust_only::method_gate::get_without_event_stream_accept_is_method_not_allowed`
- `mcp_server_enforced::rust_only::method_gate::get_and_post_without_bearer_are_unauthorized`
- `mcp_server_enforced::rust_only::method_gate::get_and_post_with_a_human_session_are_unauthorized`
- `mcp_server_enforced::rust_only::method_gate::get_and_post_with_a_revoked_bearer_are_unauthorized`

## MCP stateless protocol headers

Nine Rust-only [stateless header tests](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs)
replay authenticated POSTs through the production router. Headerless `initialize` returns the requested
version in an SSE result. A matching unknown header and body version also returns an SSE result, with
the negotiated `2025-11-25` fallback. Initialize header mismatch and invalid UTF-8 return JSON-RPC
`-32600`. A `2026-07-28` initialize with a conflicting `Mcp-Method` returns `-32020`.

For `tools/list`, an invalid UTF-8 version header or an unknown version without `_meta` returns plain
text. With matching `_meta`, the request reaches negotiation and returns JSON-RPC `-32022` with the
supported versions. A notification carrying that same metadata still returns the plain-text refusal.
All nine passed with the captured status, content type and response bytes, exactly one persisted token
stamp each, and no session header. The initialize fixture substitutes the running build's server version.

- `mcp_server_enforced::rust_only::stateless_headers::initialize_without_a_version_header_is_served`
- `mcp_server_enforced::rust_only::stateless_headers::initialize_with_a_mismatched_version_header_returns_invalid_request`
- `mcp_server_enforced::rust_only::stateless_headers::initialize_with_a_non_utf8_version_header_returns_invalid_request`
- `mcp_server_enforced::rust_only::stateless_headers::initialize_with_a_matching_unknown_version_is_served_with_the_fallback`
- `mcp_server_enforced::rust_only::stateless_headers::modern_initialize_with_a_contradictory_method_header_returns_header_mismatch`
- `mcp_server_enforced::rust_only::stateless_headers::request_with_a_non_utf8_version_header_returns_plain_text`
- `mcp_server_enforced::rust_only::stateless_headers::request_with_an_unknown_version_header_without_meta_returns_plain_text`
- `mcp_server_enforced::rust_only::stateless_headers::request_with_an_unknown_version_header_and_matching_meta_reaches_negotiation`
- `mcp_server_enforced::rust_only::stateless_headers::notification_with_an_unknown_version_header_and_matching_meta_returns_plain_text`

## MCP method headers and request metadata

Nine more Rust-only [stateless header tests](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs)
exercise the mounted POST path. At `2026-07-28`, `tools/list` with complete metadata requires
`Mcp-Method`, and `tools/call` and `prompts/get` with complete metadata and matching method
headers require `Mcp-Name`. When a tool call lacks both headers and metadata, the missing method
header wins. All four refusals return HTTP 400 and JSON-RPC `-32020`. A legacy `2025-06-18`
header serves `ping` over SSE without either method header.

A modern `tools/list` with matching `Mcp-Method` and a headerless `server/discover` with empty
`params` each return HTTP 400 and JSON-RPC `-32602`, naming the missing metadata keys. Supplying
a metadata version with an absent or mismatched protocol header instead returns HTTP 400 and
JSON-RPC `-32020` with the corresponding message. All nine passed in process with the exact
response body, content type, one persisted token stamp and no session header.

- `mcp_server_enforced::rust_only::stateless_headers::modern_request_with_meta_and_without_a_method_header_is_refused`
- `mcp_server_enforced::rust_only::stateless_headers::modern_tool_call_without_a_name_header_is_refused`
- `mcp_server_enforced::rust_only::stateless_headers::modern_prompt_get_without_a_name_header_is_refused`
- `mcp_server_enforced::rust_only::stateless_headers::missing_method_takes_precedence_over_missing_name_and_meta`
- `mcp_server_enforced::rust_only::stateless_headers::legacy_version_without_a_method_header_serves_ping`
- `mcp_server_enforced::rust_only::stateless_headers::modern_request_with_a_method_header_and_without_meta_is_invalid`
- `mcp_server_enforced::rust_only::stateless_headers::headerless_discovery_without_meta_is_invalid`
- `mcp_server_enforced::rust_only::stateless_headers::request_meta_requires_a_version_header`
- `mcp_server_enforced::rust_only::stateless_headers::request_meta_requires_a_matching_version_header`

## MCP stateless dispatch

Eight Rust-only [stateless dispatch tests](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs)
exercise authenticated POSTs through the production mount. The same unknown method yields the Kotlin
`-32601` message over HTTP 200 SSE without metadata and HTTP 404 JSON with matching per-request
metadata. A headerless `initialize` reaches the handler at its requested `2026-07-28` version and
returns rmcp's negotiated `2025-11-25` fallback. Discovery carrying a protocol version without
client capabilities returns HTTP 400 and `-32602` naming the missing key.

A self-contained modern `tools/list` succeeds both alone and after a valid authenticated
`server/discover`. The second POST sends its own bearer and metadata. The replies use distinct RPC
ids and pin the advertised versions, the full tool list and rmcp's retained result and cache fields.
An initialized notification returns an empty HTTP 202. A client JSON-RPC response receives HTTP 400
and `-32600` without an id. All eight passed with exact status, content type and body, one persisted
token stamp per POST and no session header.

- `mcp_server_enforced::rust_only::stateless_headers::request_without_meta_serves_its_rpc_error_over_http_200`
- `mcp_server_enforced::rust_only::stateless_headers::headerless_initialize_uses_the_body_version_and_returns_the_negotiated_fallback`
- `mcp_server_enforced::rust_only::stateless_headers::tools_list_negotiates_successfully_with_request_metadata`
- `mcp_server_enforced::rust_only::stateless_headers::unknown_method_with_request_metadata_returns_http_404`
- `mcp_server_enforced::rust_only::stateless_headers::discovery_without_client_capabilities_returns_invalid_params`
- `mcp_server_enforced::rust_only::stateless_headers::authenticated_discovery_is_followed_by_a_separately_authenticated_tools_list`
- `mcp_server_enforced::rust_only::stateless_headers::notification_returns_an_empty_http_202`
- `mcp_server_enforced::rust_only::stateless_headers::a_json_rpc_response_is_rejected_without_echoing_its_id`

## MCP POST parsing, token stamps and session identifiers

Fourteen Rust-only [POST tests](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs)
exercise the production mount in process. Six fixture cases pin status, content type and exact body.
Malformed JSON and a batch return the captured Kotlin 400 responses. The nesting tests include the
captured refusal with 129 nested arrays and pin the boundary in an unused field. There are two
outer objects in these requests. At 127 total containers, `tools/list` returns all eleven tools.
At 128, the mount returns HTTP 400 with `Invalid message: JSON nesting exceeds 127 containers`.
The approved rmcp response for `{}` is 415. Null `read_page` arguments produce the missing-id tool
error on the POST. Array arguments return JSON-RPC `-32602` with `Invalid params` and the original id.

A SQLite trigger counts persisted `last_used_at` writes. Each fixture and boundary case stamps once,
as does each request in a sequence of three successful POSTs. An rmcp version-header refusal
stamps once. Disallowed Host and Origin each return the captured 403 without a stamp. Revocation
changes a successful tool call into HTTP 401 with no additional stamp or handler construction.
The same authenticated tool list is returned with no session identifier, an arbitrary
`Mcp-Session-Id` header, or an arbitrary `sessionId` query. Each POST stamps once and the server
issues no session header.

- `mcp_server_enforced::rust_only::post_body_and_stamps::malformed_json_returns_the_kotlin_parse_refusal`
- `mcp_server_enforced::rust_only::post_body_and_stamps::a_json_rpc_batch_returns_the_kotlin_array_refusal`
- `mcp_server_enforced::rust_only::post_body_and_stamps::the_captured_request_with_129_nested_arrays_is_refused`
- `mcp_server_enforced::rust_only::post_body_and_stamps::nesting_at_127_containers_in_an_unused_field_is_accepted`
- `mcp_server_enforced::rust_only::post_body_and_stamps::nesting_at_128_containers_in_an_unused_field_is_refused`
- `mcp_server_enforced::rust_only::post_body_and_stamps::an_empty_object_returns_rmcps_typed_parse_refusal`
- `mcp_server_enforced::rust_only::post_body_and_stamps::null_arguments_reach_the_tool_as_absent`
- `mcp_server_enforced::rust_only::post_body_and_stamps::array_arguments_return_invalid_params_with_the_request_id`
- `mcp_server_enforced::rust_only::post_body_and_stamps::each_authenticated_post_stamps_once`
- `mcp_server_enforced::rust_only::post_body_and_stamps::a_revoked_bearer_returns_401_before_any_tool_or_stamp`
- `mcp_server_enforced::rust_only::post_body_and_stamps::a_post_refused_by_rmcp_still_stamps_once`
- `mcp_server_enforced::rust_only::post_body_and_stamps::a_disallowed_host_does_not_stamp_the_bearer`
- `mcp_server_enforced::rust_only::post_body_and_stamps::a_disallowed_origin_does_not_stamp_the_bearer`
- `mcp_server_enforced::rust_only::post_body_and_stamps::a_session_id_header_or_query_is_ignored`

## MCP request arguments and cancellation

Eleven Rust-only [request ownership tests](../../crates/plainbase-testkit/tests/mcp_server_enforced.rs)
cover the mounted tool paths. With and without per-request metadata, the same tool error echoes `1e2`
or accepts an unquoted argument key, and a lone surrogate reaches proposal validation and persists the
captured replacement byte in a pending create proposal. At exactly 4 MiB of incoming bytes, both the
quoted and bare argument keys reach the tool. The oversized request returns 413 with the exact
refusal body after one stamp and before handler construction.
Two concurrent HTTP clients use the same JSON-RPC id and each receives its own argument spelling.

The harness uses Hyper's production HTTP/1 settings for connection tests. An injected response write
error cancels the handler token while the proposal insert is still held. A separate cancellation POST
naming the held call returns an empty 202, and the original POST still receives the proposal result.
The forced-close test joins the aborted connection before cancelling the server token and reads zero
response bytes. All three scenarios check the pending proposal's exact stored bytes and ticket retirement
after release. Nine cases run in process. The two real TCP disconnect tests cover the headerless
and per-request metadata paths. The macOS sandbox denied both loopback binds. The coordinator owns their
socket rerun.

- `mcp_server_enforced::rust_only::request_ownership::raw_exponent_spelling_reaches_the_tool_on_both_paths`
- `mcp_server_enforced::rust_only::request_ownership::a_lone_surrogate_reaches_create_proposal_validation_on_both_paths`
- `mcp_server_enforced::rust_only::request_ownership::an_unquoted_argument_key_reaches_the_tool_on_both_paths`
- `mcp_server_enforced::rust_only::request_ownership::the_four_mib_body_cap_admits_the_boundary_and_refuses_an_oversize_post`
- `mcp_server_enforced::rust_only::request_ownership::the_four_mib_body_cap_admits_a_post_with_a_bare_argument_key`
- `mcp_server_enforced::rust_only::request_ownership::concurrent_clients_reusing_an_id_get_their_own_argument_tree`
- `mcp_server_enforced::rust_only::request_ownership::a_real_socket_disconnect_leaves_the_headerless_tool_running`
- `mcp_server_enforced::rust_only::request_ownership::a_real_socket_disconnect_leaves_the_per_request_tool_running`
- `mcp_server_enforced::rust_only::request_ownership::a_failed_response_write_cancels_the_token_but_the_held_hop_finishes`
- `mcp_server_enforced::rust_only::request_ownership::posted_cancellation_is_accepted_and_the_original_result_still_arrives`
- `mcp_server_enforced::rust_only::request_ownership::forced_close_lets_a_started_tool_finish_without_delivering_a_response`

## Tool availability results

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpAvailabilityResultTest.kt` | `read_page reports root_unavailable and tells the agent to keep citations when the root is down` | `mcp_availability_result::read_page_reports_root_unavailable_and_tells_the_agent_to_keep_citations_when_the_root_is_down` | The enforced mount returns an MCP tool error with `root_unavailable` and `keep your citations` to the READ_ONLY bearer after the fixture marks `docs` unavailable. |
| `frameworks/mcp/McpAvailabilityResultTest.kt` | `read_page reports absence_unverified when a live binding is temporarily missing from the snapshot` | `mcp_availability_result::read_page_reports_absence_unverified_when_a_live_binding_is_temporarily_missing_from_the_snapshot` | The same bearer gets an MCP tool error with `absence_unverified`, `KEEP your citations`, and `do not re-create it` after the fixture leaves the binding in limbo. |
| `frameworks/mcp/McpAvailabilityResultTest.kt` | `propose_change maps a root outage inside the outer MCP error boundary` | `mcp_availability_result::propose_change_maps_a_root_outage_inside_the_outer_mcp_error_boundary` | The PROPOSE bearer sends the pinned `docs` edit with the seeded base hash. The MCP tool boundary returns `root_unavailable` and `Nothing was written` as a tool error. |

## Discussion tool results

The request parser cases are recorded in [the protocol ledger](../protocol/protocol.md#discussion_request_parserrs).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpDiscussionTest.kt` | `all four tools honor configured disable without consulting an excluded sync root` | `mcp_discussion::all_four_tools_honor_configured_disable_without_consulting_an_excluded_sync_root` | Disabled results hide the seeded comment, distinguish pinned writes from bare-ID misses, and retain the audit decisions, zero store calls, and exact thread bytes. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should share list and detail bytes with REST and expose immediate MCP writes` | `mcp_discussion::should_share_list_and_detail_bytes_with_rest_and_expose_immediate_mcp_writes` | Compares exact MCP text and REST bodies for page and root lists, detail, and a cursor continuation. Checks immediate write visibility, comment IDs, commit key, Unicode markdown, and two discussion audits. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should recheck agent modes for discussion reads and writes with enforced=true` | `mcp_discussion::should_recheck_agent_modes_for_discussion_reads_and_writes_with_enforced_true` | READ_ONLY reads and gets forbidden for both writes. PROPOSE and COMMIT can start, read, and comment. Six discussion audit rows. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should recheck agent modes for discussion reads and writes with enforced=false` | `mcp_discussion::should_recheck_agent_modes_for_discussion_reads_and_writes_with_enforced_false` | Repeats the same role, result, and audit assertions with enforcement off. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should refuse revoked sessions without candidates or existence details` | `mcp_discussion::should_refuse_revoked_sessions_without_candidates_or_existence_details` | Under R5-A4, both read and both write POSTs and the GET return HTTP 401 after revocation. The POSTs reveal no candidates and produce no facade calls or audit rows. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should defer unregistered root errors until the write gate and hide them after revocation` | `mcp_discussion::should_defer_unregistered_root_errors_until_the_write_gate_and_hide_them_after_revocation` | The valid token's write records one allowed audit before `invalid_root`. After revocation the same input receives HTTP 401 without the root name, another facade call, or another audit row. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should not offer retry candidates when another claimant cannot be inspected` | `mcp_discussion::should_not_offer_retry_candidates_when_another_claimant_cannot_be_inspected` | A bare detail and reply both return `root_unavailable` without candidates after another configured claimant is marked unavailable. The reply audit keeps the bare resource. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should match REST refusal codes for stale pages and resolved discussions` | `mcp_discussion::should_match_rest_refusal_codes_for_stale_pages_and_resolved_discussions` | Both stale responses contain `page_changed`. The absent-quote MCP response contains `invalid_anchor`. Both adapters expose equal `error.code` values for the absent quote and the reply after a REST resolve. The MCP reply is flagged as an error. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should deny all four grammar-valid calls after an open session expires` | `mcp_discussion::should_deny_all_four_grammar_valid_calls_after_an_open_session_expires` | Under R5-A4, the four valid POSTs and a GET return HTTP 401 after the four-second bearer expires. The POSTs reveal no candidates and produce no additional facade calls or audit rows. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should keep safe read failures inside an open SSE session` | `mcp_discussion::should_keep_safe_read_failures_inside_an_open_sse_session` | Separate POSTs for the same bearer keep both the private storage diagnostics and the unexpected failure out of client text, return `content_unreadable` and `internal`, and let the next root list succeed. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should preserve exclusive cursors and advancing empty filtered root pages` | `mcp_discussion::should_preserve_exclusive_cursors_and_advancing_empty_filtered_root_pages` | Five starts produce an empty filtered root page with a cursor and a one-item page list with a cursor. Both continuation cursors use primitive text, and both MCP continuation results match REST byte for byte. |
| `frameworks/mcp/McpDiscussionTest.kt` | `should show disabled reads without opening the discussion store` | `mcp_discussion::should_show_disabled_reads_without_opening_the_discussion_store` | Page, root and detail reads on the read-only root succeed with zero store calls. The page result reports `read_only_root`, and the write returns `root_not_editable` with one denial audit. |

Rust-only coverage under R5-A4. `mcp_discussion::rust_only::revoked_and_expired_requests_have_the_exact_unauthorized_body` compares the exact authentication body on GET and discussion tool POSTs for both revoked and expired bearers.

`mcp_discussion::rust_only::schema_values_and_numeric_cursors_use_primitive_content` checks textual schema primitives and conversion of a numeric cursor to its text.

## Mounted facade identity

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpFacadeIdentityTest.kt` | `should reject an unauthenticated SSE connection before factory construction` | `mcp_facade_identity::should_reject_an_unauthenticated_sse_connection_before_factory_construction` | Partial under the stateless ruling. The same raw unauthenticated GET returns the exact HTTP 401 body with zero factory invocations. |
| `frameworks/mcp/McpFacadeIdentityTest.kt` | `should pass the captured agent and existing guarded facades through the real SSE mount` | `mcp_facade_identity::should_pass_the_captured_agent_and_existing_guarded_facades_through_the_real_sse_mount` | Partial under the stateless ruling. One authenticated POST constructs one handler. Its dispatch receives the minted agent, original guarded facades, the intentionally absent discussion facade, the same set of root names, and the write cap. It returns the exact empty proposal result. |
| `frameworks/mcp/McpFacadeIdentityTest.kt` | `should contain a missing test-only discussion facade and keep the SSE session open` | `mcp_facade_identity::should_contain_a_missing_test_only_discussion_facade_and_keep_the_sse_session_open` | Partial under the stateless ruling. The missing test-only facade yields the exact internal tool error. The next POST returns the exact empty proposal result. Both dispatches receive the minted token ID. |

## Root pin results

The other root-pin cases are recorded in the ambiguity rows above, the [guard ledger](../guard/ktor.md),
and the [service ledger](../domain/service.md).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| `frameworks/mcp/McpRootPinTest.kt` | `get_page_metadata + validate_links honor the same root pin (root=ghost -> invalid_root)` | `mcp_root_pin::get_page_metadata_validate_links_honor_the_same_root_pin_root_ghost_invalid_root` | Both tools return text containing `invalid_root` for the seeded ID and `ghost` with the READ_ONLY bearer. |
| `frameworks/mcp/McpRootPinTest.kt` | `propose_change edit pin: a READ_ONLY agent is denied BEFORE the pin is durable-validated` | `mcp_root_pin::propose_change_edit_pin_a_read_only_agent_is_denied_before_the_pin_is_durable_validated` | The READ_ONLY bearer sends the valid `docs` edit pin and gets a tool error containing `forbidden`. |
