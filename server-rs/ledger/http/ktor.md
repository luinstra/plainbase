# Ledger: http/ktor

One row per Kotlin test that exercises these files. An em dash in a Kotlin test name is written as a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| HttpStartPolicyTest.kt | unconfigured and held admission refuse then explicit ordinary or durable pending publication opens once | `http_call_admission::tests::unconfigured_and_held_admission_refuse_then_explicit_ordinary_or_durable_pending_publication_opens_once` | Ported unconfigured refusal, ordinary arm/open, terminal close and repeated-arm assertions. Held and pending-publication assertions are not applicable because pending launch was dropped. |
| HttpStartPolicyTest.kt | failed publication stays held until terminal cleanup and never admits a request | not applicable | Retired under the desktop ruling. The thrown sentinel, held refusal and late-publication refusal all require the retired publication callback. |
| HttpStartPolicyTest.kt | ready adapter claims once and disposes one handle even if a fetched callback is delivered after close | not applicable | dropped by the 2026-11-13 ruling. OwnedServerReady fences a Ktor ApplicationStarted subscription absent from the Rust accept loop. |
| HttpStartPolicyTest.kt | terminal cleanup racing registration disposes a late returned handle and fences its fetched callback | not applicable | dropped by the 2026-11-13 ruling. OwnedServerReady fences a Ktor ApplicationStarted subscription absent from the Rust accept loop. |
| HttpStartPolicyTest.kt | synchronous delivery before handle publication disposes the returned handle once | not applicable | dropped by the 2026-11-13 ruling. OwnedServerReady fences a Ktor ApplicationStarted subscription absent from the Rust accept loop. |
| LoginRateLimiterTest.kt | repeated failures past the threshold for one (IP, username) → Throttle | `login_rate_limiter::tests::repeated_failures_past_the_threshold_for_one_ip_username_throttle` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | a DIFFERENT IP for the SAME username is Allowed: never a global per-username lockout | `login_rate_limiter::tests::a_different_ip_for_the_same_username_is_allowed_never_a_global_per_username_lockout` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | the SAME IP across DIFFERENT usernames is throttled by the per-IP key | `login_rate_limiter::tests::the_same_ip_across_different_usernames_is_throttled_by_the_per_ip_key` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | the window relaxes after it elapses | `login_rate_limiter::tests::the_window_relaxes_after_it_elapses` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | a fresh limiter instance (restart) is Allowed: the in-process reset-on-restart tradeoff | `login_rate_limiter::tests::a_fresh_limiter_instance_restart_is_allowed_the_in_process_reset_on_restart_tradeoff` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | a fully-aged key is dropped on the next check: the map shrinks back toward idle | `login_rate_limiter::tests::a_fully_aged_key_is_dropped_on_the_next_check_the_map_shrinks_back_toward_idle` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | the map stays bounded under many distinct keys: never exceeds the hard cap | `login_rate_limiter::tests::the_map_stays_bounded_under_many_distinct_keys_never_exceeds_the_hard_cap` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | FAIL-CLOSED: a brand-new key under attack still throttles even with the map saturated | `login_rate_limiter::tests::fail_closed_a_brand_new_key_under_attack_still_throttles_even_with_the_map_saturated` | ported, same inputs and assertions with a deterministic monotonic clock |
| LoginRateLimiterTest.kt | an actively-attacked key survives a flood of distinct keys: it stays HOT, never evicted | `login_rate_limiter::tests::an_actively_attacked_key_survives_a_flood_of_distinct_keys_it_stays_hot_never_evicted` | ported, same inputs and assertions with a deterministic monotonic clock |
| CompanionProtectedRoutingTest.kt | native source limiter survives reconnects generations forged headers and username rotation | `companion_protected_routing::native_source_limiter_survives_reconnects_generations_forged_headers_and_username_rotation` (pending host rerun) | The loopback TCP port expects 401, 401 and 429 across three connections, changing forwarded headers and usernames, and exactly two password verifications. Companion generations, the companion source key and its tracked keys are retired under the desktop ruling. The sandbox denied the bind. The round coordinator owns the host rerun. |
| SecureContextTest.kt | loopback is secure regardless of proto headers | `secure_context::tests::loopback_is_secure_regardless_of_proto_headers` | Ported with the same two inputs and expectations. |
| SecureContextTest.kt | non-loopback https from an allowlisted source is secure | `secure_context::tests::non_loopback_https_from_an_allowlisted_source_is_secure` | Ported with the same input and expectation. |
| SecureContextTest.kt | non-loopback https from a NON-allowlisted source is not secure (the spoof case) | `secure_context::tests::non_loopback_https_from_a_non_allowlisted_source_is_not_secure_the_spoof_case` | Ported with the same input and expectation. |
| SecureContextTest.kt | allowlisted source presenting http is not secure | `secure_context::tests::allowlisted_source_presenting_http_is_not_secure` | Ported with the same input and expectation. |
| SecureContextTest.kt | allowlisted source with a duplicate proto containing http is not secure | `secure_context::tests::allowlisted_source_with_a_duplicate_proto_containing_http_is_not_secure` | Ported with the same input and expectation. |
| SecureContextTest.kt | allowlisted source with a trailing/blank empty proto token is not secure (spoofer-appended blank) | `secure_context::tests::allowlisted_source_with_a_trailing_blank_empty_proto_token_is_not_secure_spoofer_appended_blank` | Ported with the same two inputs and expectations. |
| SecureContextTest.kt | plain HTTP with no proxy config is not secure | `secure_context::tests::plain_http_with_no_proxy_config_is_not_secure` | Ported with the same input and expectation. |
| SecureContextTest.kt | WI-9 body-credential gate verdicts: a routable plaintext peer refuses; loopback + allowlisted-https admit | `secure_context::tests::wi_9_body_credential_gate_verdicts_a_routable_plaintext_peer_refuses_loopback_allowlisted_https_admit` | Ported with the same three predicate inputs and expectations; does not claim route execution. |
| SecureContextTest.kt | insecureHttp permits bind only; it does not enter or relax the secure-context predicate | `secure_context::tests::insecure_http_permits_bind_only_it_does_not_enter_or_relax_the_secure_context_predicate` | Ported with the same direct configuration, bind-policy assertion and predicate assertion. |
| TransportSettingsTest.kt | transportSettings projects concrete defaults for a loopback config | `transport_settings::tests::transport_settings_projects_concrete_defaults_for_a_loopback_config` | Ported with the same configuration, limits, ordered hosts/origins and cookie assertion. |
| TransportSettingsTest.kt | transportSettings projects explicit MCP values and secure cookie for a routable config | `transport_settings::tests::transport_settings_projects_explicit_mcp_values_and_secure_cookie_for_a_routable_config` | Ported with the same configuration, limits and duplicate explicit values. |
| ManagedAdmissionTest.kt | managed refusal precedes collaborators body entry and all index or filesystem effects | `managed_admission::managed_refusal_precedes_collaborators_body_entry_and_all_index_or_filesystem_effects` (partial) | The bound listener returns the original Host and Origin refusals with 1000 bytes withheld. The handler-only observer stays at zero. Snapshot identity, checkpoints, search state and the original file stay unchanged, with no upload. The matching Origin then gets 201, one handler poll and the expected disk bytes. The exact zero accesses to `extract`, `mutate` and `read` are not ported under the recorded `u-comp` decision on MockK internals. The sealed `Services` accessors have no common observation seam, and `RouteParts` cannot substitute the mutating facade. `http-module` owns that route composition boundary. The host run passes; it first exposed the absent-Origin admission fixed in `managed_http_policy.rs`. |
| ManagedAdmissionTest.kt | normal assembly preserves Host Origin and MCP behavior and has no managed instance header | `managed_admission::normal_assembly_preserves_host_origin_and_mcp_behavior_and_has_no_managed_instance_header` | In ordinary assembly without enforced auth, the arbitrary Host gets 200 on health and rescan without an Origin. Health has no instance header and anonymous MCP still gets 401. Passes on the host. |

`ManagedHttpPolicy.bind` validation now returns `ManagedHttpPolicyError`, retaining both diagnostic messages.
The Kotlin startup callback propagates these through `runServer` cleanup and `DesktopServeCommand.runAsMain`'s
inner catch to `rethrowServeFailure`, then its outer Exception catch diagnoses `desktop-serve: <message>` and returns 1.
No backend capability error is converted here.

Rust-only coverage: 36 raw Host/Origin cases in `managed_http_policy::tests::host_origin_predicate_cases`, including
portless Host on port 80, absent Origin on an unsafe method (refused 403 `cross_origin`, as Kotlin's exact
Origin-list comparison does; an earlier pin admitted it), HTTPS default port 443, duplicate Host, and foreign Origin on GET.
Six added cases cover HTTP and HTTPS doubled ports, bracketed IPv6 doubled ports, malformed configured origins,
trailing-dot Host refusal (already enforced by exact comparison), and bracketed IPv6 HTTPS default-port equivalence.
Default-port folding now requires exactly one port delimiter outside a bracketed literal. Before that fix, the
HTTP doubled-port fixture failed with admission (`None`) instead of `(403, cross_origin)` (exit 101).
Binding tests cover closed-before-publication admission, exact refusal messages, connector bounds, retry after invalid
input, read-only identity access, and concurrent publish-once behavior. The external identity-write compile-fail
fixture failed before privatizing the field because the write compiled successfully (exit 101); it now passes.
All policy, binding, secure-context and transport fixtures and their loaders use `tests/fixtures/http-policy/`.
Fixture loaders assert all corpus counts, including the single compile-fail identity case. No `ht-policy/` loader remains.
Restoring the old transport fixture path after the directory rename made the focused transport tests fail to compile
with a missing `ht-policy/transport_settings.json` (exit 101); updating the loader restores execution.


## HTTP admission

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| HttpCallAdmissionTest.kt | should consume a fenced first arm without reopening pending=false | `http_call_admission::tests::should_consume_a_fenced_first_arm_without_reopening_pending_false` | Ported fence, consumed first arm and repeated-arm failure. Pending publication assertion is removed with that API. |
| HttpCallAdmissionTest.kt | should consume a fenced first arm without reopening pending=true | not applicable | Pending launch and held admission were dropped. The ordinary variant above covers the surviving fence. |
| HttpCallAdmissionTest.kt | should preserve a completed fence between initial observation and arm pending=false | `http_call_admission::tests::should_preserve_a_completed_fence_between_initial_observation_and_arm_pending_false` | Adapted the beforeArm latch to holding the state mutex while the armer starts. The nonblocking fence finishes before releasing that mutex; arm then returns false and remains consumed. No publication callback survives. |
| HttpCallAdmissionTest.kt | should preserve a completed fence between initial observation and arm pending=true | not applicable | Pending launch and held admission were dropped. |
| HttpCallAdmissionTest.kt | held publication refuses without waiting then admits only after durable completion | `http_call_admission::tests::retirement_waits_for_a_structured_child_after_admission_closes` | The desktop ruling retires held publication. The existing ordinary test arms, admits a ticket, clones it after close and verifies that the admitted count drops to zero when its last owner completes. |
| HttpCallAdmissionTest.kt | Stop fences held publication without blocking or reopening admission | `http_call_admission::tests::should_preserve_a_completed_fence_between_initial_observation_and_arm_pending_false` | The desktop ruling retires the publication result. The existing ordinary test checks that Stop returns while the state mutex is held and that new admission still refuses after the blocked arm completes. |
| HttpCallAdmissionTest.kt | terminal close before held publication skips all publication work | `http_call_admission::tests::an_admission_that_wins_close_stays_counted_until_its_last_clone_drops` | The desktop ruling retires the skipped publication callback. The existing ordinary test checks that terminal close refuses a fresh request even while a previous ticket is live. |
| HttpCallAdmissionTest.kt | retirement waits for a structured child after admission closes | `http_call_admission::tests::retirement_waits_for_a_structured_child_after_admission_closes` | Completed work drops immediately; request/child/reentry clones share one ticket. Close does not retire it; the waiter remains blocked until the child drops. Coroutine cancellation and thread interruption have no Rust counterpart. |
| ServerRunTest.kt | H1 real REST PUT remains admitted through engine stop and final call completion chunked=false | deferred | `server_run::h1_real_rest_put_remains_admitted_through_engine_stop_and_final_call_completion_chunked` checks the fixed-length disconnect and shutdown refusals. It mints the commit bearer through the serving token service. The authenticated PUT keeps one ticket after its save writes the file. The app and search database close observers each require zero tickets and the updated bytes. Stop-worker retries, coroutine job identity and Koin context close retire. The sandbox denied the port-selection bind. The `u-run` coordinator owns the host rerun and early app database close probe. |
| ServerRunTest.kt | H1 real REST PUT remains admitted through engine stop and final call completion chunked=true | deferred | The same data-driven Rust test mints through the serving token service, uses an incomplete chunked PUT and checks the same admission, response, durability and close outcomes. The first variant's denied bind prevented this variant from running. The `u-run` coordinator owns the host rerun and early app database close probe. |
| ServerRunTest.kt | H2 real MCP proposal keeps the SSE GET and POST ordered through engine cancellation | deferred | `server_run::h2_real_mcp_proposal_keeps_the_sse_get_and_post_ordered_through_engine_cancellation` mints the propose bearer through the serving token service, sends a built-in-authenticated `propose_change` POST and holds the delegate across forced shutdown. It polls every 100 ms for 8.5 s with one call still admitted, the data-directory lock held, and neither database close entered. After release, each close observes zero admissions and reads a full proposal row through the serving app database. The test compares the recorded rows and the Kotlin-asserted fields, checks the original page bytes, requires exit 0, and checks lock release. Stateless Streamable HTTP retires SSE GET ordering. The sandbox denied the port-selection bind, so the coordinator owns the host rerun before this row can be closed. |

Rust-only tests: `admit_racing_close_rechecks_the_phase_under_the_ledger_lock` pauses before the lock, closes, then
resumes and requires refusal with count zero; `an_admission_that_wins_close_stays_counted_until_its_last_clone_drops`
covers the opposite ordering; `force_fences_new_work_without_retiring_running_tickets_or_reopening` covers monotonic
terminal state and retention of existing tickets; `poisoned_state_still_admits_and_retires_tickets_during_unwinding` covers poison recovery
and nonpanicking retirement during a work panic; `refusal_codes_and_messages_keep_the_http_contract` reads the two frozen
refusal values from `tests/fixtures/http-admission/refusals.tsv`. The poison test replaces the removed publication-panic
scenario: there is no surviving publication callback, but the same state lock must remain usable after poisoning.

The engine lifecycle table records the surviving `KtorNeverStartedNativeTest` and `KtorCoroutineFailureNativeTest` cases.
The stop-worker and process-global collector mechanics are retired. `ServerRunHookTest`'s held-PUT cases (they read
`CallJobObservation` facts) belong to the process-hook suite;
`ServerRunTest.kt:623` and `ServerRunOwnershipTest.kt:584` only check that admission is open before start. The old companion
transport and pending-launch admission fixtures were retired. The surviving managed admission tests belong to `u-server`.

`AdmissionError::AlreadyArmed` retains the IllegalStateException text. Kotlin's `KtorServer.arm` catch-all closes its ready
owner and rethrows the arm failure; the Rust server owner must similarly clean up and propagate this typed error. The
unexpected-phase check cannot fail through this API: the only failed initial transition targets are closed or forced.
`CallJobObservation`, its observer-registration error and `ORIGINAL_CALL_JOB_KEY` are Ktor-specific test/attribute plumbing;
this synchronous unit replaces Job identity and completion callbacks with one shared `Arc<Ticket>`. No HTTP request
extension integration is claimed here. Nothing in the Rust server interrupts threads, so the interrupt-preserving
barrier and test-cleanup arms have no counterpart. No JVM oracle is needed for static refusal vocabulary.

## Retired pending readiness tests

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/PendingServerReadyNativeTest.kt | actual pending file publication refuses HTTP calls before release then opens readiness | not applicable | The native CIO pending file publication held off real HTTP calls until release and then opened readiness. The desktop ruling drops enrollment, held admission, launch baselines, and the local provisioning and migration workflow (designs/desktop-model.md:51-53). |
| frameworks/ktor/PendingServerReadyNativeTest.kt | required arming holds an actual CIO start until its once-only public ready publication | not applicable | The native CIO pending start required arming before it could publish readiness once, and fenced late callbacks after stop. The desktop ruling drops enrollment, held admission, launch baselines, and the local provisioning and migration workflow (designs/desktop-model.md:51-53). |

## Blocking hops

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only D1 case 1 | `http_call_admission::tests::dropping_the_connection_future_keeps_the_save_admitted_until_it_completes` | Dropping the in-memory HTTP connection future leaves the running save admitted. The released save finishes once and the count reaches zero. |
| n/a | Rust-only D1 case 4 | `http_call_admission::tests::force_skips_a_queued_save_and_retires_its_ticket` | With one blocking worker held, force skips the queued save, the first save still completes, and both tickets retire. |
| n/a | Rust-only D1 case 7 | `http_call_admission::tests::a_full_blocking_pool_queues_a_save_and_answers_success_after_release` | A second save waits for the one blocking worker, then runs and yields HTTP 200. Both tickets retire. |
| n/a | Rust-only D1 case 8 | `http_call_admission::tests::hop_panic_answers_the_frozen_500_and_retires_its_ticket` | A panic yields the typed hop failure and the frozen HTTP 500 JSON bytes from Ktor's catch-all contract. The ticket retires during cleanup. |

## CSRF Origin verdict

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| CsrfOriginVerdictTest.kt:30 | an ABSENT Origin/Referer is allowed (fail-closed-WHEN-PRESENT) | `csrf_origin_verdict::an_absent_origin_referer_is_allowed_fail_closed_when_present` | Same pure verdict inputs and result. An absent value permits the request to proceed. |
| CsrfOriginVerdictTest.kt:34 | a malformed present Origin is rejected | `csrf_origin_verdict::a_malformed_present_origin_is_rejected` | Same malformed URL and false verdict. |
| CsrfOriginVerdictTest.kt:38 | behind a trusted proxy, Origin matching X-Forwarded-Host (https) is accepted port-agnostically | `csrf_origin_verdict::behind_a_trusted_proxy_origin_matching_x_forwarded_host_https_is_accepted_port_agnostically` | Same trusted peer, HTTPS, external host and different hop port. |
| CsrfOriginVerdictTest.kt:43 | behind a trusted proxy, an X-Forwarded-Host carrying an explicit :443 still matches port-agnostically | `csrf_origin_verdict::behind_a_trusted_proxy_an_x_forwarded_host_carrying_an_explicit_443_still_matches_port_agnostically` | Same forwarded authority with explicit port and true verdict. |
| CsrfOriginVerdictTest.kt:47 | behind a trusted proxy, a CROSS-origin Origin (not the X-Forwarded-Host) is rejected | `csrf_origin_verdict::behind_a_trusted_proxy_a_cross_origin_origin_not_the_x_forwarded_host_is_rejected` | Same trusted peer and cross-origin host refusal. |
| CsrfOriginVerdictTest.kt:51 | behind a trusted proxy, an http Origin with X-Forwarded-Proto: https is a scheme mismatch → rejected | `csrf_origin_verdict::behind_a_trusted_proxy_an_http_origin_with_x_forwarded_proto_https_is_a_scheme_mismatch_rejected` | Same matching external host and HTTP/HTTPS mismatch refusal. |
| CsrfOriginVerdictTest.kt:55 | X-Forwarded-Host from a NON-allowlisted peer is ignored: the strict host:port compare applies | `csrf_origin_verdict::x_forwarded_host_from_a_non_allowlisted_peer_is_ignored_the_strict_host_port_compare_applies` | Same routable peer outside the CIDR. The forwarded host has no effect on the direct refusal. |
| CsrfOriginVerdictTest.kt:66 | a direct request with a matching host:port is accepted (the original strict path) | `csrf_origin_verdict::a_direct_request_with_a_matching_host_port_is_accepted_the_original_strict_path` | Same direct peer, host and explicit port with a true verdict. |
| CsrfOriginVerdictTest.kt:70 | a direct request with a mismatched host is rejected (cross-origin) | `csrf_origin_verdict::a_direct_request_with_a_mismatched_host_is_rejected_cross_origin` | Same direct peer, mismatched host and matching port with a false verdict. |

`origin_and_referer_verdicts_match_the_captured_cio_requests` replays the header inputs and request
authority of 20 captured CIO requests through the Rust Origin guard. The raw scheme-relative capture
reached asset filename validation with 400 `invalid_asset_request`. Ktor 3.5.2's string URL parser
also resolves the same scheme-relative authority, so the fixture expects the guard to pass.

## Proxy identity extraction

The HTTP layer maps `PrincipalExtractionError::SessionCookie` and the logout route's cookie error to the Kotlin
[`URLDecodeException` handler](../../../server/src/main/kotlin/com/plainbase/frameworks/ktor/KtorServer.kt#L581),
which returns 400 `invalid_query` with `malformedQueryMessage(call.request.rawQueryParameters)`.
The Rust error text `malformed percent escape in session cookie` omits the Ktor exception detail
logged at DEBUG. Map `PrincipalExtractionError::Store` to the Kotlin
[`Throwable` catch-all](../../../server/src/main/kotlin/com/plainbase/frameworks/ktor/KtorServer.kt#L605),
which returns 500 `internal_error`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ProxyIdentityExtractionTest.kt:46 | secure context + right secret + a clean identity → Human(proxy, value), Source.PROXY | `proxy_identity_extraction::secure_context_right_secret_a_clean_identity_human_proxy_value_source_proxy` | With proxy auth enabled, the trusted HTTPS hop and matching secret resolve `Human("proxy", "alice@idp")` with proxy source and no seam CSRF token. |
| ProxyIdentityExtractionTest.kt:53 | the identity value is trimmed | `proxy_identity_extraction::the_identity_value_is_trimmed` | The same space-padded subject and correct secret resolve `Human("proxy", "bob")`. |
| ProxyIdentityExtractionTest.kt:58 | a forged identity from a NON-allowlisted peer → InsecureTransportRefused (gate fails before secret/header) | `proxy_identity_extraction::a_forged_identity_from_a_non_allowlisted_peer_insecure_transport_refused_gate_fails_before_secret_header` | The same peer outside the configured CIDR receives the transport refusal despite HTTPS and the correct secret. |
| ProxyIdentityExtractionTest.kt:63 | an in-CIDR peer without X-Forwarded-Proto: https → InsecureTransportRefused (gate fails before secret) | `proxy_identity_extraction::an_in_cidr_peer_without_x_forwarded_proto_https_insecure_transport_refused_gate_fails_before_secret` | The same in-CIDR peer with no forwarded proto value receives the transport refusal despite the correct secret. |
| ProxyIdentityExtractionTest.kt:68 | a WRONG secret over a trusted transport → Resolved(Anonymous), never a Human, never a 400 | `proxy_identity_extraction::a_wrong_secret_over_a_trusted_transport_resolved_anonymous_never_a_human_never_a_400` | The same wrong secret resolves an anonymous principal over trusted HTTPS. |
| ProxyIdentityExtractionTest.kt:73 | a MISSING secret over a trusted transport → Resolved(Anonymous) (constant-time, no early-out) | `proxy_identity_extraction::a_missing_secret_over_a_trusted_transport_resolved_anonymous_constant_time_no_early_out` | The same empty secret list resolves an anonymous principal. The assertion covers the verdict. |
| ProxyIdentityExtractionTest.kt:78 | an odd-length secret → Resolved(Anonymous) (fixed-length digest compare, no length leak) | `proxy_identity_extraction::an_odd_length_secret_resolved_anonymous_fixed_length_digest_compare_no_length_leak` | The same one-character secret resolves an anonymous principal. The assertion covers the verdict. |
| ProxyIdentityExtractionTest.kt:83 | a DUPLICATE secret header → not authenticated, even when one copy is correct (BLOCKING-1) | `proxy_identity_extraction::a_duplicate_secret_header_not_authenticated_even_when_one_copy_is_correct_blocking_1` | Both original lists resolve anonymously: two correct values and one correct value followed by garbage. |
| ProxyIdentityExtractionTest.kt:90 | a multi-value/duplicate identity header (with the right secret) → ProxyIdentityRejected(MULTI_VALUE) | `proxy_identity_extraction::a_multi_value_duplicate_identity_header_with_the_right_secret_proxy_identity_rejected_multi_value` | The same ordered subject list and correct secret yield the multi-value rejection. |
| ProxyIdentityExtractionTest.kt:95 | a blank identity header (right secret) → ProxyIdentityRejected(BLANK) | `proxy_identity_extraction::a_blank_identity_header_right_secret_proxy_identity_rejected_blank` | The same three spaces and correct secret yield the blank rejection. |
| ProxyIdentityExtractionTest.kt:100 | a control-char identity (right secret) → ProxyIdentityRejected(CONTROL_CHARS) | `proxy_identity_extraction::a_control_char_identity_right_secret_proxy_identity_rejected_control_chars` | The same embedded NUL and correct secret yield the control-character rejection. |
| ProxyIdentityExtractionTest.kt:107 | an oversized identity (right secret) → ProxyIdentityRejected(OVERSIZED) | `proxy_identity_extraction::an_oversized_identity_right_secret_proxy_identity_rejected_oversized` | The same 257 ASCII characters and correct secret yield the oversized rejection. |
| none (Rust-only) | secret-mismatch INFO line names the socket peer | `proxy_identity_extraction::secret_mismatch_info_names_the_socket_peer` | Pins the diagnostic from `PrincipalExtraction.kt:244` at the HTTP header adapter. A wrong secret over trusted HTTPS resolves anonymously and emits one INFO message naming the socket peer, with two distinct forwarded values present. Substituting the first forwarded value in the diagnostic alone fails the message assertion. |
| none (Rust-only) | malformed session cookie on an ordinary route answers 400 `invalid_query` | `rest_error_contract::malformed_session_cookie_on_tree_answers_invalid_query` | Enforced builtin auth, `GET /api/v1/tree` with `Cookie: pb_session=%zz` answers 400 `invalid_query` with `query string contains malformed percent-encoding`. Seen red as 500 `internal_error`. |
| none (Rust-only) | malformed session cookie on logout answers 400 `invalid_query` | `rest_error_contract::malformed_session_cookie_on_logout_answers_invalid_query` | The same cookie on `POST /api/v1/logout` takes the auth route's cookie error to the same 400 `invalid_query`. Seen red as 500 `internal_error`. The MCP mount resolves bearer tokens only and never decodes the cookie, so it answers 401 and needs no arm. |

## Sealed route context

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only facade boundary | `route_context_boundary::no_facade_outside_blocking_run` | The external compile-fail fixture verifies that sealed state has no facade accessors, the blocking wrapper's services are private, and a facade borrow cannot be returned from a hop. |
| n/a | Rust-only pre-seal overrides | `route_context::test_overrides_are_applied_before_seal` | Applies the fixed principal, supplied discussion facade and 32-byte write cap represented by `GuardedApplicationTestSupport.kt` before sealing. Checks extraction and facade identity inside an admitted hop, the discussion-registration flag, and both body caps. |
| n/a | Rust-only BUILTIN refusal | `route_context::builtin_cookie_less_request_is_anonymous_and_read_requires_authentication` | A request without credentials resolves anonymously in the assembled BUILTIN context. The guarded read of a known page returns the typed anonymous policy denial, which the REST error funnel maps to authentication required. |
| n/a | Rust-only primary from the registry | `route_context::primary_comes_from_the_registry` | The sealed state enumerates `archive` before `docs` and reports `docs` as primary. Selecting the first configured root failed this case with `archive`; restoring the registry lookup passes. |

Support sources contain no test declarations. `AmbiguousIdMap.kt` is ported in
`plainbase-testkit/tests/support/ambiguous_id_map.rs` as four delegating id-map fixtures.
`DiscussionTransportSeed.kt` is ported in `plainbase-testkit/tests/support/discussion_seed.rs`.

## Shell script hash

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ShellScriptHashNativeTest.kt:32 | nonAsciiBootstrapHashUsesUtf8Bytes | `shell_script_hash_native::non_ascii_bootstrap_hash_uses_utf8_bytes` | Hashes the same inline shell containing é, € and 😀. The expected digest uses the original explicit UTF-8 byte sequence and standard padded Base64. Runs with the fixture gate. |

## Request layers and conformance liveness

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only admission refusal before arm | `ktor_server::tests::admission_refuses_before_arm_without_reaching_the_handler` | A fresh HTTP/1 connection gets 503, `Connection: close`, and the exact starting envelope before the handler runs. |
| n/a | Rust-only admission refusal after close | `ktor_server::tests::admission_refuses_after_close_without_reaching_the_handler` | A fresh HTTP/1 connection gets 503, `Connection: close`, and the exact shutdown envelope before even the fallback handler runs. |
| n/a | Rust-only admission refusal on an existing keep-alive connection | `ktor_server::tests::admission_refuses_after_close_on_an_open_keep_alive_connection` | The admitted route answers 200 and sees its ticket. After close, the same connection receives the shutdown refusal with the handler count unchanged. |
| n/a | Rust-only nested blocking wait control | `conformance_liveness::deadlock_control_detects_nested_blocking_wait` | A hop joins a task queued on the same one-worker blocking pool. The parent observes nested entry and the request watchdog in order, then kills the process group and reaps its leader. Suppressing either marker fails at its corresponding parent deadline. |
| n/a | Rust-only size-one conformance runner | `conformance_liveness::size_one_conformance_liveness` | The child uses one libtest thread and the size-one runtime configuration, skipping the parent tests and shared helper entries. Its summary matches the empty module list. A wedged case injected into the child hit the external deadline and was named in the failure. The conformance unit adds the actual suite modules. |

Moving admission inside routing with `route_layer` made both after-close tests fail on their handler counter,
while the before-arm test passed. All three pass with admission restored around the whole router.

## Refused HTTP/1 request bodies

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only over-cap Content-Length drain | `ktor_server::tests::drain_over_cap_content_length` | The capped reader returns the full 413 after 129 bytes at a 128-byte cap. A large unread remainder and then a second request produce 200 on the same HTTP/1 stream. |
| n/a | Rust-only over-cap chunked drain | `ktor_server::tests::drain_over_cap_chunked` | The same cap and reuse assertion hold when the refusal arrives partway through a chunk, before the client writes the rest and the chunk terminator. |
| n/a | Rust-only malformed-target drain | `ktor_server::tests::drain_malformed_target` | A malformed percent escape returns the full `invalid_path` 400 before any upload bytes, then preserves reuse after the body ends. |
| n/a | Rust-only admission refusal drain and close | `ktor_server::tests::drain_admission_refusal_then_close` | The client reads the complete starting 503 and `Connection: close` before sending a remainder larger than one read. EOF follows the remainder. |
| n/a | Rust-only managed Host refusal drain and close | `ktor_server::tests::drain_managed_host_refusal_then_close` | The client reads the complete managed 421 and `Connection: close` before finishing the body and observing EOF. This is the accepted Hyper wire behavior. |
| n/a | Rust-only managed Origin refusal drain and close | `ktor_server::tests::drain_managed_origin_refusal_then_close` | The client reads the complete managed 403 and `Connection: close` before finishing the chunked body and observing EOF. This is the accepted Hyper wire behavior. |
| n/a | Rust-only held remainder read deadline | `ktor_server::tests::drain_held_remainder_ends_at_the_supplied_deadline` | With a supplied 1 s timeout, body progress at half the interval does not extend it: EOF arrives within [0.9 s, 1.25 s) of the 413 being received, so a fresh interval after progress (1.5 s) fails. No admission ticket is held after the 413. |
| n/a | Rust-only shared deadline after drain completion | `ktor_server::tests::drain_completion_does_not_renew_the_read_deadline` | Completing the refused body at half the interval leaves the original deadline in effect: EOF arrives within [0.9 s, 1.25 s) of the 413 being received, so a fresh interval after the drain (1.5 s) fails. |
| n/a | Rust-only unpolled Expect body after an early refusal | `ktor_server::tests::drain_skips_an_unpolled_expect_continue_body` | A complete 400 is the first response. There is no 100 and the connection closes without the client sending the body, as accepted for Hyper. |
| n/a | Rust-only drain panic containment | `ktor_server::tests::drain_panic_is_logged_and_closes_the_connection` | A refused, completely sent body that panics when polled by the drain is logged through the connection's dispatcher and the connection closes well before the read deadline. |
| n/a | Rust-only mutation-gate refusal over the wire, Content-Length | `route_support::cookie_mutation_without_csrf_is_refused_then_the_connection_serves_again_fixed` | A cookie-authenticated PUT without its synchronizer token goes through `mutating_principal_or_refuse` and the layer stack. The real 403 `csrf_failed` is read while the body is withheld, then the body is sent and a second request answers 200 on the same socket. |
| n/a | Rust-only mutation-gate refusal over the wire, chunked | `route_support::cookie_mutation_without_csrf_is_refused_then_the_connection_serves_again_chunked` | The same sequence with chunked upload framing. |
| n/a | Rust-only unknown Expect | `ktor_server::tests::unknown_expect_is_refused_before_body_and_connection_is_reusable` | An unknown `Expect`, alone or beside `100-continue` in either field order, gets an empty 417 while the body is withheld, then the body and a second request answer 200 on the same socket. |
| n/a | Rust-only header line limit, accepted | `ktor_server::tests::header_line_at_8_kib_is_accepted` | An 8192-byte header line, split across writes, is served. |
| n/a | Rust-only header line limit, refused | `ktor_server::tests::header_line_over_8_kib_is_refused_and_connection_closes` | An 8193-byte and a 16 KiB header line each get Hyper's 400 and the connection closes. |

The managed and admission drain cases send no request `Connection: close`. The Kotlin production-server declarations at
`ServerRunTest.kt:679` and `:741` use authenticated PUTs and check for no mutation in the production server body drain rows below.

## HTTP engine and stop sequence

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only first engine failure delivery | `ktor_server::tests::engine_task_failure_logs_both_and_delivers_first_construction_payload_once` | An application panic and a later typed error log in order, with both the outer and inner error messages. The latch stays clear and the next request answers 200. The first stop resumes the original panic payload, a later stop succeeds, and the report has a single Construction entry. |
| n/a | Rust-only typed engine error at stop | `ktor_server::tests::engine_error_reaches_first_stop_typed_once` | A child fails when stop signals disposal. The first `stop()` result downcasts to the original error, a later `stop()` succeeds, and the single Construction entry retains the cause chain. |
| n/a | Rust-only escaped connection panic | `ktor_server::tests::engine_connection_pipeline_panic_leaves_latch_unrequested_and_next_request_answers_200` | A panic outside request containment closes its connection, leaves the latch clear and reaches the stop caller as one retained Construction failure. The next connection answers 200. |
| n/a | Rust-only transient accept and missing Host | `ktor_server::tests::engine_retries_accept_io_and_inserts_local_authority_without_host` | The `before_accept` injection and an accept I/O error both permit retry. The next request has no Host, sees its actual local socket authority and peer IP in extensions, and answers 200. The report stays clean. |
| n/a | Rust-only terminal accept and first stop cause | `ktor_server::tests::engine_terminal_accept_failure_records_once_and_preserves_first_stop_cause` | A terminal accept panic records Construction and hands the latch its message. In the EOF-first case the accept seam requests stdin EOF just before returning the terminal error, which adds one report entry and leaves the EOF cause intact. Process exit belongs to the assembly. |
| n/a | Rust-only terminal accept racing stop | `ktor_server::tests::engine_terminal_accept_failure_survives_a_racing_stop` | Acceptor disposal holds a terminal error until the stop caller enters the pre-stop hook. The terminal exit adds exactly one Construction entry, and the latch keeps stdin EOF. |
| n/a | Rust-only application disposal at stop | `ktor_server::tests::engine_application_disposal_is_signalled_and_joined_before_waiting_failure_delivery` | Stop signals the application child and the waiting caller stays blocked through held disposal. The typed disposal error is recorded once and delivered to the waiting caller. The concurrent stop succeeds. |
| n/a | Rust-only idle keep-alive timeout | `ktor_server::tests::engine_keep_alive_closes_at_header_read_timeout` | After one 200, the connection closes at the shortened header timeout. Production defaults to `READ_TIMEOUT`. |
| n/a | Rust-only refusal deadline across drain and next headers | `ktor_server::tests::engine_refused_body_completion_does_not_renew_next_header_deadline` | After the complete 413 and ticket retirement, the client sends the remainder at half the interval and sends the next headers after the original deadline. The engine closes without a second response. |
| n/a | Rust-only single stop seam failures | `ktor_server::tests::engine_each_stop_seam_runs_once_and_returns_typed_failure_after_ticket_drain` | Both seams run once in order for each error or panic. After the ticket retires, the teardown owner gets the original typed error or panic. A concurrent caller waiting on the same drain and a later caller both see the failure kind and diagnostic. |
| n/a | Rust-only D1 case 3, held save through forced close | `ktor_server::tests::engine_stop_waits_for_a_held_save_after_forced_connection_close` | A routed blocking save keeps its ticket after the connection drops. The lifecycle owner reaches the database closer only after one completed save and zero tickets. Removing the ticket barrier admits the closer with one ticket and zero completed saves. |
| n/a | Rust-only stop before start | `ktor_server::tests::engine_stop_before_start_runs_terminal_once_and_refuses_start` | Unarmed start, a second arm and start after stop return typed errors. Stop forces with no listener and runs the terminal callback once. |

`RawHttpTestSupport.kt` is support-only. `support::raw_http::desktop_http` preserves header-first sending, the
five-second read timeout, the 16,384-byte response limit and the implicit body read for a successful `GET /healthz`.
The independent socket-bind witness still needs a host that permits loopback binds.

## HTTP stop failures, forced close and readiness

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only mixed stop-seam failures, both orders | `ktor_server::tests::engine_mixed_stop_failures_keep_the_first_and_retain_the_second_once` | A before-stop error followed by an after-stop panic returns the typed error and retains the panic payload once. Reversing the failure kinds resumes the original panic and retains the typed error once. A second stop still fails with the primary and adds no secondaries. |
| n/a | Rust-only late application panic and waiting owner | `ktor_server::tests::engine_late_application_panic_goes_to_waiting_caller_and_stop_keeps_its_error` | A served request establishes readiness. After the child panic the latch remains clear and another request answers 200. The waiting join receives the original panic and the concurrent stop retains its distinct typed error. The report has exactly one Construction entry. `app-serve` owns the `run_server` outcome assertion. |
| n/a | Rust-only shutdown with a held body remainder | `ktor_server::tests::engine_forced_close_ends_a_held_remainder_with_no_admission_ticket` | The full 413 arrives and part of the unread body flows with zero admission tickets. A remainder stays unsent, and forced shutdown closes the connection before the read deadline. |
| n/a | Rust-only after-stop error at the resource-owner boundary | `ktor_server::tests::engine_after_stop_error_is_retained_as_the_owners_stop_failure` | `stop_retaining` hands the resource owner the typed stop failure once. A later `stop` still observes the failure. |
| n/a | Rust-only before-stop panic with a held ticket | `ktor_server::tests::engine_before_stop_panic_still_stops_and_drains_before_database_close` | The after-stop hook proves engine shutdown ran. The actual resource walk waits through HTTP teardown before entering the app-database closer with zero tickets. The before-stop panic appears once as a Resource failure. |
| n/a | Rust-only forced close through the MCP module | `http_server::forced_close_joins_the_negotiated_mcp_connection_before_cancelling_the_service` | The composed module accepts an agent bearer and holds a negotiated search at its blocking hop. The engine drops the observed transport before cancelling the MCP token. The client reads zero status-line bytes, and the held ticket retires after release. |
| n/a | Rust-only successful listener readiness | `ktor_server::tests::engine_real_listener_publishes_ephemeral_address_and_serves` (pending host rerun) | The witness expects one INFO event with the configured `LocalHost` spelling and the actual ephemeral port. The sandbox denied the bind before the assertion. |
| n/a | Rust-only waiting bind failure | `ktor_server::tests::engine_waiting_bind_failure_finishes_stop_without_readiness` | A typed bind error returns after teardown, with no bound address or readiness event. With loopback allowed, an occupied port yields `AddrInUse` and refuses a connection after the occupying socket closes. The sandbox exercises the teardown assertions using a failing bind. |
| n/a | Rust-only waiting post-bind failure | `ktor_server::tests::engine_waiting_post_bind_failure_closes_listener_and_keeps_original` (pending host rerun) | An error and a panic from the post-bind hook each survive a distinct teardown failure. Start waits for stop completion, and a connection to the former listener is refused on return. The sandbox denied the bind before the hook ran. |

## HTTP upload and lifecycle seam witnesses

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only D1 case 2, disconnect during upload | `ktor_server::tests::engine_disconnect_during_upload_never_runs_the_save` | The fixed-length and chunked PUTs reach a handler body poll, then disconnect with a remainder unsent. The read fails, the ticket retires and the fake store retains the original page bytes. A complete PUT changes the same store. |
| n/a | Rust-only D1 case 6, close racing admission and one-shot arm | `http_call_admission::tests::admit_racing_close_rechecks_the_phase_under_the_ledger_lock`, `an_admission_that_wins_close_stays_counted_until_its_last_clone_drops`, `unconfigured_and_held_admission_refuse_then_explicit_ordinary_or_durable_pending_publication_opens_once`, `poisoned_state_still_admits_and_retires_tickets_during_unwinding` | The existing witnesses hold a request at the lock boundary until close returns, check the opposite winning order, assert `AlreadyArmed` on a second arm, and exercise poison-tolerant ticket retirement. |
| n/a | Rust-only D1 case 9, forbidden pool calls | `http_server::blocking_pool_clippy_rejects_each_disallowed_method` | The seven independent snippets resolve against built Tokio and each fails with exactly one `clippy::disallowed_methods` error under the workspace Clippy config. |
| n/a | Rust-only body-entry observation | `ktor_server::tests::engine_observes_only_the_first_handler_body_poll` | The unread body drains without a marker. The admitted upload marks its first poll while bytes are still withheld, reads the full upload and emits no second marker. |
| n/a | Rust-only post-bind hold | `ktor_server::tests::engine_post_bind_hook_holds_start_while_the_listener_serves` (pending host rerun) | The test requires a real ephemeral listener to serve `GET /healthz` and allow stop while the start caller is held. The sandbox denied the bind before those assertions. |
| n/a | Rust-only unprintable engine failure | `ktor_server::tests::engine_failure_whose_display_panics_still_records_one_construction_entry` | An engine error whose `Display` panics still records one Construction entry with a fallback message, and the original error is kept for its lifecycle owner. |
| n/a | Rust-only pre-stop hold | `ktor_server::tests::engine_pre_stop_hook_holds_shutdown_after_admission_closes` | With the stop hook held, an existing connection receives the shutdown 503, close header and envelope. Engine stop finishes after the hook releases. |

## HEAD wire framing

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| HeadWireTest.kt | HEAD $path matches GET metadata without body bytes before the next response | deferred | `head_wire::head_path_matches_get_metadata_without_body_bytes_before_the_next_response` has the three original request targets and asserts both status lines, GET body length, matching JSON response headers, and zero HEAD bytes before the next 200 response. The sandbox denied the loopback bind. Coordinator owns the host rerun. |

## REST error contract

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| RestErrorContractTest.kt | failed body stream propagates failure without declared length partial=$partial | `rest_error_contract::failed_body_stream_propagates_failure_without_declared_length_partial_false`, `rest_error_contract::failed_body_stream_propagates_failure_without_declared_length_partial_true` | With and without a consumed prefix, the read preserves the failure message and I/O source chain, replacing throwable identity. Downstream writes stay at zero and the clean exact-cap read still succeeds. |
| RestErrorContractTest.kt | a malformed percent-escape answers 400 invalid_path in the envelope - never a 500 | deferred | `rest_error_contract::a_malformed_percent_escape_answers_400_invalid_path_in_the_envelope_never_a_500` sends the three original raw targets to the real HTTP server. The sandbox denied the bind before any requests were sent. Coordinator owns the host rerun. |
| RestErrorContractTest.kt | unknown /api/* paths answer 404 not_found in the envelope - never 200 + the SPA shell | `rest_error_contract::unknown_api_paths_answer_404_not_found_in_the_envelope_never_200_the_spa_shell` | The three original GETs answer 404 with a JSON `not_found` envelope. The original HEAD also answers 404. |
| RestErrorContractTest.kt | a thrown CancellationException is classified by the frozen-envelope catch-all | `rest_error_contract::a_thrown_cancellation_exception_is_classified_by_the_frozen_envelope_catch_all` (partial) | A panicking handler yields 500 `internal_error` without panic text or a backtrace. The thrown cancellation probe is retired because a dropped request future needs no handler. |
| RestErrorContractTest.kt | a cancelled call logs NO operator ERROR, while a genuine failure still does | `rest_error_contract::a_cancelled_call_logs_no_operator_error_while_a_genuine_failure_still_does` (partial) | The genuine fault logs ERROR `unhandled error serving /__boom-probe`. Scoped tracing replaces Logback attachment and detachment. The cancellation severity arm is retired because a dropped request future needs no handler. |
| RestErrorContractTest.kt | a locally detected short body answers 400 without invoking downstream work | `rest_error_contract::a_locally_detected_short_body_answers_400_without_invoking_downstream_work` (partial) | The short body gives 400 `invalid_request_body` and its exact message, invokes no downstream work, and gives no matching ERROR in scoped tracing. The exact and capped reads keep their 200 status and text. Logback attachment and detachment are retired. |
| RestErrorContractTest.kt | a bare {path...} mount point answers a clean 400 naming the expected form, not the URI | `rest_error_contract::a_bare_path_mount_point_answers_a_clean_400_naming_the_expected_form_not_the_uri` | The four original mounts give JSON 400 `invalid_path` with the exact expected form and no quoted request URI. |

## Embedded shell bootstrap hash

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ShellScriptHashNativeTest.kt:15 | embeddedBootstrapHashMatchesBodyBytes | deferred | `shell_script_hash_native::embedded_bootstrap_hash_matches_body_bytes` compares the original embedded bytes between the ASCII script delimiters with the UTF-8 encoding of the sole attribute-free script, then compares an independent SHA-256 and padded Base64 hash with the production extractor. The coordinator owns execution against the real frontend dist at the round-end step. |

## Shell document security headers

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ShellSecurityHeadersTest.kt:26 | should match the shared server resource template to the actual product document CSP builder | `shell_security_headers::should_match_the_shared_server_resource_template_to_the_actual_product_document_csp_builder` | Reads the shared protocol template that the Kotlin build copies as a resource. Requires its trailing LF and compares the rest exactly with the production builder using the original hash placeholder. |
| ShellSecurityHeadersTest.kt:48 | the inline bootstrap ends before the first stylesheet in the bundled shell | deferred | `shell_security_headers::the_inline_bootstrap_ends_before_the_first_stylesheet_in_the_bundled_shell` checks the count and position of inline scripts against the first stylesheet link. The coordinator owns execution against the real frontend dist at the round-end step. |
| ShellSecurityHeadersTest.kt:59 | the bundled shell links the app stylesheet, then generic, the selected definitions and the custom override | deferred | `shell_security_headers::the_bundled_shell_links_the_app_stylesheet_then_generic_the_selected_definitions_and_the_custom_override` checks the whole ordered list and the single app stylesheet. The coordinator owns execution against the real frontend dist at the round-end step. |
| ShellSecurityHeadersTest.kt:78 | the shell CSP is stamped on BOTH shell-serving paths with the full directive set + companion headers | `shell_security_headers::the_shell_csp_is_stamped_on_both_shell_serving_paths_with_the_full_directive_set_companion_headers` | The real landing and fallthrough tail each return 200, all nine policy fragments and the two companion headers, with neither legacy framing nor the private marker. |
| ShellSecurityHeadersTest.kt:97 | ordinary TCP cannot select private shell representation by spoofing its marker | `shell_security_headers::ordinary_tcp_cannot_select_private_shell_representation_by_spoofing_its_marker` | The ordinary in-process route receives the original spoofed request header and returns 200 without that header. This is the router-level check exercised by Kotlin's test application. |
| ShellSecurityHeadersTest.kt:105 | the 404-with-shell-body answer carries the same headers as the 200 shell | `shell_security_headers::the_404_with_shell_body_answer_carries_the_same_headers_as_the_200_shell` | The first response for the unregistered root is 404 and carries the full shell policy and both companion headers. |
| ShellSecurityHeadersTest.kt:120 | the script-src hash equals a fresh sha256 of the served shell's inline block (not a constant) | `shell_security_headers::the_script_src_hash_equals_a_fresh_sha256_of_the_served_shells_inline_block_not_a_constant` | Recomputes the hash from the embedded shell shared by the route and checks its prefix and quoted value in the response CSP. |
| ShellSecurityHeadersTest.kt:129 | [B4] the text/html gate covers prefix-collision shell paths and skips api/asset responses | `shell_security_headers::b4_the_text_html_gate_covers_prefix_collision_shell_paths_and_skips_api_asset_responses` | The two lookalike paths carry the full policy. The API miss returns 404 without CSP and both linked fixture bundle assets omit CSP. |
| ShellSecurityHeadersTest.kt:154 | [B1] a non-HTML static asset carries no document CSP, including on a conditional re-request | `shell_security_headers::b1_a_non_html_static_asset_carries_no_document_csp_including_on_a_conditional_re_request` | The favicon returns 200 without CSP. The port retains the ETag-first, Last-Modified-second request branch. The current response emits neither validator, so the first GET is the exercised case. |
| ShellSecurityHeadersTest.kt:178 | a StatusPages JSON error envelope carries no shell CSP (it is JSON, not text/html) | `shell_security_headers::a_status_pages_json_error_envelope_carries_no_shell_csp_it_is_json_not_text_html` | The composed API error route returns 404 without document CSP. |
| ShellSecurityHeadersTest.kt:186 | the inline-script extractor fails closed on 0 and on 2 inline scripts, and yields one hash for the real shell | `shell_security_headers::the_inline_script_extractor_fails_closed_on_0_and_on_2_inline_scripts_and_yields_one_hash_for_the_fixture_shell` (fixture half), shipped-shell half deferred | The exact zero- and two-script inputs return the typed extractor error and the fixture shell yields a hash beginning with `sha256-`. The coordinator owns execution of `shell_security_headers::the_inline_script_extractor_fails_closed_on_0_and_on_2_inline_scripts_and_yields_one_hash_for_the_real_shell` against the real frontend dist at the round-end step. |

## Explicit static routing

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| StaticMountBanTest.kt:13 | no source under server/src/main/kotlin mounts static content | `static_mount_ban::no_source_under_server_src_main_kotlin_mounts_static_content` | The equivalent source scan covers the shipped Rust crates and reports paths constructing a generic tower-http directory or file service. |
| StaticMountBanTest.kt:29 | KtorServer registers no index.html default | `static_mount_ban::ktor_server_registers_no_index_html_default` | The router source has no explicit tower-http directory-index enablement. The static-mount scan also rules out its implicit index behavior. |

## Theme wire framing

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ThemeWireTest.kt | GET detector observes the complete namespace body before the next response | deferred | `theme_wire::get_detector_observes_the_complete_namespace_body_before_the_next_response` checks 404, a following 200 on the same connection, and a positive leftover byte count equal to the one Content-Length field. The sandbox denied the loopback bind. Coordinator owns the host rerun. |
| ThemeWireTest.kt | HEAD $path matches GET metadata without body bytes before the next response | deferred | `theme_wire::head_path_matches_get_metadata_without_body_bytes_before_the_next_response` checks all five original paths for the same 404 and four identical headers, a complete positive GET body, zero HEAD bytes, and both following 200 responses. The sandbox denied the loopback bind. Coordinator owns the host rerun. |
| ThemeWireTest.kt | HEAD $path refuses the method without body bytes before the next response | deferred | `theme_wire::head_path_refuses_the_method_without_body_bytes_before_the_next_response` checks all three original endpoints for 405 and the five exact header fields, zero HEAD bytes, and a following 200. The sandbox denied the loopback bind. Coordinator owns the host rerun. |

## Principal extraction and proxy diagnostics

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| DirectClientHeaderSpoofTest.kt:34 | a forged X-Forwarded-User from a routable peer with NO secret → InsecureTransportRefused (not a Human) | `direct_client_header_spoof::a_forged_x_forwarded_user_from_a_routable_peer_with_no_secret_insecure_transport_refused_not_a_human` | The routable peer with no proto or secret and the claimed admin identity is refused. |
| DirectClientHeaderSpoofTest.kt:39 | a forged header from a routable peer claiming https but outside the CIDR → InsecureTransportRefused | `direct_client_header_spoof::a_forged_header_from_a_routable_peer_claiming_https_but_outside_the_cidr_insecure_transport_refused` | The same peer claiming HTTPS and presenting the guessed secret is refused. |
| DirectClientHeaderSpoofTest.kt:45 | a peer INSIDE the CIDR + https but a WRONG secret → Resolved(Anonymous), never a Human | `direct_client_header_spoof::a_peer_inside_the_cidr_https_but_a_wrong_secret_resolved_anonymous_never_a_human` | The trusted HTTPS peer presenting the guessed secret resolves anonymously. |
| DirectClientHeaderSpoofTest.kt:50 | the ONLY path to a proxy Human is in-CIDR + https + the correct secret | `direct_client_header_spoof::the_only_path_to_a_proxy_human_is_in_cidr_https_the_correct_secret` | The trusted HTTPS peer presenting the configured secret resolves the proxy admin identity. |
| nativeTest/frameworks/ktor/PrincipalExtractionNativeTest.kt:24 | a credential-less request resolves to Anonymous | `principal_extraction_native::a_credential_less_request_resolves_to_anonymous` | The mounted credential-free seam answers GET /whoami with 200 and decoded text `anonymous`. |
| nativeTest/frameworks/ktor/PrincipalExtractionNativeTest.kt:39 | the existing open surface still serves | `principal_extraction_native::the_existing_open_surface_still_serves` | The composed module over the native REST fixture answers GET /healthz with 200. |
| PrincipalExtractionSourceTest.kt:21 | a cookie-resolved Human carries Source.COOKIE AND a non-null csrf token (the enforceCsrf invariant) | `principal_extraction_source::a_cookie_resolved_human_carries_source_cookie_and_a_non_null_csrf_token_the_enforce_csrf_invariant` | The original authenticated session with a 32-byte synchronizer token yields cookie source and a present token. |
| PrincipalExtractionSourceTest.kt:35 | a bearer-resolved Agent carries source == null (CSRF-exempt) | `principal_extraction_source::a_bearer_resolved_agent_carries_source_null_csrf_exempt` | The original loopback bearer resolves with absent source. |
| PrincipalExtractionSourceTest.kt:47 | an Anonymous resolution carries source == null | `principal_extraction_source::an_anonymous_resolution_carries_source_null` | The original credential-free loopback input resolves with absent source. |
| ProxyAuthDiagnosabilityTest.kt:54 | CIDR miss vs proto mismatch vs secret mismatch are three DISTINCT log lines, identical client response | `proxy_auth_diagnosability::cidr_miss_vs_proto_mismatch_vs_secret_mismatch_are_three_distinct_log_lines_identical_client_response` | The original inputs preserve both transport refusals, the anonymous secret-miss result, and exactly one matching diagnostic category per capture with the other two absent. Scoped tracing replaces the Logback appender under the mechanics ruling. |
| ProxyAuthDiagnosabilityTest.kt:74 | no log line carries the secret value or the identity value | `proxy_auth_diagnosability::no_log_line_carries_the_secret_value_or_the_identity_value` | Across the same three decisions the captured messages omit both original sensitive values. Scoped tracing replaces the Logback appender under the mechanics ruling. |

## Proxy authentication and identity precedence

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| nativeTest/frameworks/ktor/ProxyAuthNativeTest.kt:31 | proxy identity authenticates + the double-submit CSRF round-trips natively | `proxy_auth_native::proxy_identity_authenticates_the_double_submit_csrf_round_trips_natively` | The composed enforced proxy graph uses the stored HMAC key. Alice's session probe returns 200 with the original JSON fragments, the captured token and retained cookie permit a native-ci mint with 201, and the response contains `pb_`. |
| nativeTest/frameworks/ktor/ProxyAuthNativeTest.kt:63 | a request with NO secret is not authenticated (401 on a gated route) | `proxy_auth_native::a_request_with_no_secret_is_not_authenticated_401_on_a_gated_route` | Alice has the proxy admin role but the identity-only token-list request gets 401. |
| ProxyIdentityExtractionTest.kt:112 | a 256-char identity is the boundary: accepted, not OVERSIZED | `proxy_identity_extraction::a_256_char_identity_is_the_boundary_accepted_not_oversized` | The original 256 ASCII characters with the right secret resolve to a human identity with the complete subject. |
| ProxyIdentityExtractionTest.kt:117 | a bearer in proxy mode still authenticates (bearer-wins, unchanged) | `proxy_identity_extraction::a_bearer_in_proxy_mode_still_authenticates_bearer_wins_unchanged` | The bearer authenticator resolves `pb_abc` to agent `token-id` in the same request as a valid proxy identity. |
| ProxyIdentityExtractionTest.kt:126 | no credentials at all in proxy mode → Resolved(Anonymous) (the gate does not fire) | `proxy_identity_extraction::no_credentials_at_all_in_proxy_mode_resolved_anonymous_the_gate_does_not_fire` | The original routable peer with empty credential lists resolves anonymously. |

## Session cookie extraction

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| SessionCookieExtractionTest.kt:21 | a valid cookie over loopback resolves to Human with the session's CSRF token | `session_cookie_extraction::a_valid_cookie_over_loopback_resolves_to_human_with_the_sessions_csrf_token` | The loopback cookie resolves to builtin `u1` with the original 32 CSRF bytes. |
| SessionCookieExtractionTest.kt:36 | a revoked/absent cookie resolves to Anonymous | `session_cookie_extraction::a_revoked_absent_cookie_resolves_to_anonymous` | Loopback cookie `garbage` resolves anonymously when the lookup returns no session. |
| SessionCookieExtractionTest.kt:41 | no credential at all resolves to Anonymous (the gate does not fire) | `session_cookie_extraction::no_credential_at_all_resolves_to_anonymous_the_gate_does_not_fire` | The original routable peer without credentials resolves anonymously with zero cookie authentications. |
| SessionCookieExtractionTest.kt:51 | a cookie over a non-secure transport is refused and the session is NEVER authenticated | `session_cookie_extraction::a_cookie_over_a_non_secure_transport_is_refused_and_the_session_is_never_authenticated` | The original routable peer with a cookie and no forwarded proto is refused before cookie authentication. |
| SessionCookieExtractionTest.kt:69 | a cookie over an allowlisted-proxy-https context is honored | `session_cookie_extraction::a_cookie_over_an_allowlisted_proxy_https_context_is_honored` | Peer `10.1.2.3` with `https` and CIDR `10.0.0.0/8` resolves the cookie to builtin `u1`. |
| SessionCookieExtractionTest.kt:81 | BEARER WINS when both a valid bearer and a cookie are present (pinned precedence) | `session_cookie_extraction::bearer_wins_when_both_a_valid_bearer_and_a_cookie_are_present_pinned_precedence` | Bearer `pb_abc` with a valid cookie resolves to agent `token-id` with zero cookie authentications. |
| SessionCookieExtractionTest.kt:99 | a stray cookie falls through to cookie auth when the bearer does NOT resolve | `session_cookie_extraction::a_stray_cookie_falls_through_to_cookie_auth_when_the_bearer_does_not_resolve` | Rejected `pb_badtoken` falls through to the cookie and resolves to builtin `u1`. |
| SessionCookieExtractionTest.kt:111 | a pb_session cookie is NOT resolved to Human when builtin auth is disabled (OFF/PROXY) - ignored as absent | `session_cookie_extraction::a_pb_session_cookie_is_not_resolved_to_human_when_builtin_auth_is_disabled_off_proxy_ignored_as_absent` | A leftover builtin cookie resolves anonymously with zero cookie authentications when builtin auth is disabled. |
| SessionCookieExtractionTest.kt:129 | the SAME cookie IS resolved to Human when builtin auth is enabled (BUILTIN) | `session_cookie_extraction::the_same_cookie_is_resolved_to_human_when_builtin_auth_is_enabled_builtin` | The same cookie resolves to builtin `u1` with builtin auth enabled. |
| SessionCookieExtractionTest.kt:142 | a bearer still authenticates in OFF/PROXY - only the cookie source is mode-gated, not the bearer | `session_cookie_extraction::a_bearer_still_authenticates_in_off_proxy_only_the_cookie_source_is_mode_gated_not_the_bearer` | Bearer `pb_abc` with a leftover cookie still resolves to agent `token-id` with builtin auth disabled. |

## Engine lifecycle

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| KtorCoroutineFailureNativeTest.kt | late disposal failure at the final handoff reaches waiting main after stop has deferred | `server_lifecycle::ktor_coroutine_failure_native::late_disposal_failure_at_the_final_handoff_reaches_waiting_main_after_stop_has_deferred` | In both assemblies, starts the waiting engine join after stop enters child disposal, holds it for 200 ms, then observes one Construction failure, clean stop and repeated cleanup, and zero admitted calls. The final CIO handoff and its collector are retired. |
| KtorCoroutineFailureNativeTest.kt | waiting main retains fatal authority until application disposal completes | `server_lifecycle::ktor_coroutine_failure_native::waiting_main_retains_fatal_authority_until_application_disposal_completes` | In both assemblies, starts the waiting engine join before stop, verifies that held disposal keeps it blocked for 200 ms, then observes the disposal failure once, clean stop and repeated cleanup, and zero admitted calls. The CIO handoff, throwable identity and stop worker are retired. |
| KtorCoroutineFailureNativeTest.kt | late fatal handoff preserves a distinct stop failure | `server_lifecycle::ktor_coroutine_failure_native::late_fatal_handoff_preserves_a_distinct_stop_failure` | In both assemblies, the waiting join stays pending during held disposal for 200 ms and receives the sole Construction failure. The first stop returns the independent post-engine `io::Error`, verified by downcast. Repeated cleanup returns an error with the same diagnostic and no source or original typed payload. No secondary stop error or admitted call remains. The CIO handoff, throwable identity and stop worker are retired. |
| KtorCoroutineFailureNativeTest.kt | a distinct startup failure does not hide the retained application failure at stop | `server_lifecycle::ktor_coroutine_failure_native::a_distinct_startup_failure_does_not_hide_the_retained_application_failure_at_stop` (pending host rerun) | The post-bind hook joins the injected child before returning a distinct startup error. The first stop returns the retained application failure and the second succeeds. The Construction report records each failure once in ordinary and managed assembly. The coordinator must rerun with loopback available because the sandbox denied the bind. Throwable identity and the collector are retired. |
| KtorCoroutineFailureNativeTest.kt | uncaught application child failure reaches the owner after drain in both assemblies | `server_lifecycle::ktor_coroutine_failure_native::uncaught_application_child_failure_reaches_the_owner_after_drain_in_both_assemblies` | Once the child finishes, the stop latch is clear and health serves 200. With `EngineFailureOwner::Stop`, the first stop returns the child failure, repeated stop succeeds, join has no failure, and the report records one Construction entry. A fresh engine starts and stops cleanly in each assembly. The collector and throwable identity are retired. |
| KtorCoroutineFailureNativeTest.kt | ordinary application child cancellation does not turn drain into failure in either assembly | `server_lifecycle::ktor_coroutine_failure_native::ordinary_application_child_cancellation_does_not_turn_drain_into_failure_in_either_assembly` | The running application child ends cleanly on stop cancellation in both assemblies. Stop succeeds, the latch stays clear, and the owner records nothing. The JVM cancellation exception and collector are retired. |
| KtorNeverStartedNativeTest.kt | stop before start never binds an owned occupied endpoint | `server_lifecycle::ktor_never_started_native::stop_before_start_completes_and_drains_admission` (partial) | Checks bounded successful stop, closed admission and zero tickets. The occupied-endpoint assertion is deferred to `http-server`, which owns the missing pre-start bind-address seam: the engine accepts the address only as an argument to `HttpServer::start`. The adjacent explicit-start test passes an occupied address through the real bind path. The stop worker and collector are retired. |
| KtorNeverStartedNativeTest.kt | explicit start still detects the owned occupied endpoint | `server_lifecycle::ktor_never_started_native::explicit_start_still_detects_the_owned_occupied_endpoint` (pending host rerun) | Starts on an endpoint occupied by a fixture listener, expects `HttpStartError::Bind` with `AddrInUse`, then checks closed admission and zero tickets after stop. The coordinator must rerun with loopback available because the sandbox denied the fixture bind. The JVM exception name and collector are retired. |
| KtorNeverStartedNativeTest.kt | stop winner refuses both later start modes and repeated stops join its worker | `server_lifecycle::ktor_never_started_native::stop_winner_refuses_both_later_start_modes_and_repeated_stops_join_its_worker` (pending host rerun) | Holds stop before the engine step, expects refused starts in both ownership modes during and after stop, holds the repeated caller for 200 ms, and expects successful completion, zero engine starts and drained admission. The coordinator must rerun with loopback available because the sandbox denied the fixture bind. The stop worker's presence and identity and the collector are retired. |
| KtorNeverStartedNativeTest.kt | admitted start serves real HTTP while its caller is held then stop drains | `server_lifecycle::ktor_never_started_native::admitted_start_serves_real_http_while_its_caller_is_held_then_stop_drains` (pending host rerun) | Keeps the actual start caller in the post-bind hook while a TCP request expects a 200 status line and stop drains admission. Releasing the caller permits bounded successful start completion. The coordinator must rerun with loopback available because the sandbox denied the bind. The stop worker and collector are retired. |

## Login media admission

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LoginFlowTest.kt | login refuses $label before password work or session creation | `login_flow::login_refuses_label_before_password_work_or_session_creation` (all 13 cases) | Under enforced builtin auth, the router sees the exact submitted Content-Type fields, including the duplicate JSON list. Each request returns 415 `unsupported_media_type` with `Login requires Content-Type: application/json`, emits no Set-Cookie, leaves the session count unchanged with zero password verifies, and the same client remains anonymous. |
| LoginFlowTest.kt | raw CIO login refuses $label without authentication work | `login_flow::raw_cio_login_refuses_label_without_authentication_work` (pending host rerun) | Seven raw TCP cases send malformed or duplicate Content-Type fields to the ordinary HTTP listener under enforced builtin auth. They expect 415 and the error code and message in the response text, no Set-Cookie, zero session rows and password verifies, and an anonymous session after forwarding any returned cookies. The sandbox denied the first loopback bind. The `u-server` coordinator owns the rerun. |
| LoginFlowTest.kt | accepted JSON media preserves the $label 400 contract | `login_flow::accepted_json_media_preserves_the_label_400_contract` | Unknown key, malformed JSON and missing password each return 400 with `invalid_auth_request` in the decoded body. Each sends no Set-Cookie and leaves zero session rows. |
| LoginFlowTest.kt | insecure credential refusal precedes the login media boundary | `login_flow::insecure_credential_refusal_precedes_the_login_media_boundary` | The extraction override refuses insecure transport. The original `text/plain` request returns 421 with `transport_insecure` in the decoded body, sends no Set-Cookie and leaves zero session rows. |
| LoginFlowTest.kt | login stays absent in $mode mode | `login_flow::login_stays_absent_in_mode_mode` | The original `text/plain` login request returns 404 in each of OFF and PROXY over the composed router. |
| LoginFlowTest.kt | a malformed login body → 400 invalid_auth_request, never 500 | `login_flow::a_malformed_login_body_400_invalid_auth_request_never_500` | The composed builtin login route returns 400 and the error code `invalid_auth_request` for JSON with the username and no password. |
| LoginFlowTest.kt | AuthMode.OFF defaults the real auth harness to an open policy | `login_flow::auth_mode_off_defaults_the_real_auth_harness_to_an_open_policy` | The real auth fixture with auth off serves an anonymous read of its seeded page with status 200. |

## Setup media admission

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| SetupMediaAdmissionTest.kt | $message preserves accepted-media malformed JSON as 400 | `setup_media_admission::message_preserves_accepted_media_malformed_json_as_400` | Under enforced builtin auth, both consume routes return 400 for the body `{` with `Content-Type: application/json; charset=UTF-8`. |
| SetupMediaAdmissionTest.kt | $message extraction refusal precedes media admission | `setup_media_admission::message_extraction_refusal_precedes_media_admission` | With the insecure-transport extraction override, both consume routes return 421 and decoded text containing `transport_insecure` for the body `{}` with `Content-Type: text/plain`. |

## Managed admission liveness

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only managed refusals with the blocking worker held | `managed_admission::rust_only::managed_refusals_complete_while_the_only_blocking_worker_is_held` | Runs the Host and Origin refusal matrix over TCP while the sole blocking worker is held in an admitted hop. Bounded response reads check that the refusals can complete without the worker. Passes on the host; before the absent-Origin fix it timed out, the RED recorded in `evidence-u-server/red-host-runs.md`. |

## Production server body drain

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ServerRunTest.kt | real CIO over-cap held chunked PUT returns prompt 413 then drains before next request without mutation | deferred | `server_run::real_cio_over_cap_held_chunked_put_returns_prompt_413_then_drains_before_next_request_without_mutation` mints the commit bearer through the serving token service, requires 413 `body_too_large` with `"max_bytes":128` after 129 bytes, then completes the chunk and requires 200 from a GET on the same socket. Both responses leave the file unchanged and the real save delegate uncalled. Exit 0 and lock reacquisition follow. The sandbox denied FSEvents startup. The `u-run` coordinator owns the host rerun. |
| ServerRunTest.kt | real CIO far over cap $framing PUT returns prompt 413 then drains a multi MiB remainder before the next request | deferred | `server_run::real_cio_far_over_cap_framing_put_returns_prompt_413_then_drains_a_multi_mib_remainder_before_the_next_request` mints through the serving token service and runs the same refusal, socket reuse, no-mutation and shutdown checks for each four MiB Content-Length and chunked PUT. Remainder write failure fails the test. The sandbox denied FSEvents startup on the first framing. The `u-run` coordinator owns the host rerun. |

## H1 fixture smoke

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only H1 fixture start and stop | deferred | `server_run::rust_only::h1_fixture_starts_and_observes_database_closes_on_stop` checks the stop barrier, one close entry and return per database, one retained stop failure, and release of the data-directory lock without a PUT in flight. The sandbox denied the port-selection bind. The `u-run` coordinator owns the host rerun. |

## H2 fixture smoke

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only H2 fixture start and stop | deferred | `server_run::rust_only::h2_fixture_starts_and_observes_database_closes_on_stop` checks exit 0, zero admissions and a successful serving-driver read at both database close entries, both close returns, and release of the data-directory lock. The sandbox denied the port-selection bind. The `u-run` coordinator owns the host rerun. |
