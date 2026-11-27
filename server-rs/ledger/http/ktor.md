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
| CompanionProtectedRoutingTest.kt | native source limiter survives reconnects generations forged headers and username rotation | deferred | Needs unported companion transport, native admission/source identity, AuthRouteHarness and HTTP login routes; plain limiter behavior is covered here |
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
| ManagedAdmissionTest.kt | managed refusal precedes collaborators body entry and all index or filesystem effects | deferred | Needs the unported HTTP server, routing and RestHarness. The pure predicate is tested separately with 36 fixture cases, including doubled-port Origin refusal and trailing-dot Host refusal; absent Origin is deliberately admitted under the owner ruling. No body-entry or side-effect ordering is claimed by those predicate tests. |
| ManagedAdmissionTest.kt | normal assembly preserves Host Origin and MCP behavior and has no managed instance header | deferred | Needs the unported ordinary listener, assembly and RestHarness. Listener policy wiring and its authority/origin sets are outside this predicate port. The standalone managed identity now has a private field and shared-reference accessor; its compile-fail fixture pins external write refusal. This does not claim ordinary-listener header behavior. |

`ManagedHttpPolicy.bind` validation now returns `ManagedHttpPolicyError`, retaining both diagnostic messages.
The Kotlin startup callback propagates these through `runServer` cleanup and `DesktopServeCommand.runAsMain`'s
inner catch to `rethrowServeFailure`, then its outer Exception catch diagnoses `desktop-serve: <message>` and returns 1.
No backend capability error is converted here.

Rust-only coverage: 36 raw Host/Origin cases in `managed_http_policy::tests::host_origin_predicate_cases`, including
portless Host on port 80, absent Origin, HTTPS default port 443, duplicate Host, and foreign Origin on GET.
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
| ServerRunTest.kt | H1 real REST PUT remains admitted through engine stop and final call completion chunked=false | deferred | Deferred to the HTTP engine job (`KtorServer` and the router). Needs the HTTP engine, body handling, route harness and resource owner, all unported. The unit test covers only ticket retention, not real HTTP, the 503 status, `Connection: close`, the refusal envelope bytes, durable bytes or database-close ordering. |
| ServerRunTest.kt | H1 real REST PUT remains admitted through engine stop and final call completion chunked=true | deferred | Deferred to the HTTP engine job, as the chunked=false row; chunked body reception is outside this module. |
| ServerRunTest.kt | H2 real MCP proposal keeps the SSE GET and POST ordered through engine cancellation | deferred | Deferred to the MCP mount job, which needs the HTTP engine first. Needs the HTTP engine, MCP mount, proposal route harness and resource owner, all unported. Original coroutine identity/attribute observations are replaced by request-extension tickets when that harness is ported. |

Rust-only tests: `admit_racing_close_rechecks_the_phase_under_the_ledger_lock` pauses before the lock, closes, then
resumes and requires refusal with count zero; `an_admission_that_wins_close_stays_counted_until_its_last_clone_drops`
covers the opposite ordering; `force_fences_new_work_without_retiring_running_tickets_or_reopening` covers monotonic
terminal state and retention of existing tickets; `poisoned_state_still_admits_and_retires_tickets_during_unwinding` covers poison recovery
and nonpanicking retirement during a work panic; `refusal_codes_and_messages_keep_the_http_contract` reads the two frozen
refusal values from `tests/fixtures/http-admission/refusals.tsv`. The poison test replaces the removed publication-panic
scenario: there is no surviving publication callback, but the same state lock must remain usable after poisoning.

Not ledgered here because their subject is another file: `KtorNeverStartedNativeTest` (all six tests call `assertDrained`,
a postcondition of `KtorServer.stop`) and `KtorCoroutineFailureNativeTest.kt:109` go to the HTTP engine job;
`ServerRunHookTest`'s held-PUT cases (they read `CallJobObservation` facts) go to the server-run control job (`ServerRunControl`);
`ServerRunTest.kt:623` and `ServerRunOwnershipTest.kt:584` only check that admission is open before start. The companion,
desktop, managed and pending-launch tests and `StatusServiceFixture` use admission through dropped files.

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
