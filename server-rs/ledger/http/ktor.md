# Ledger: http/ktor

One row per Kotlin test that exercises these files. An em dash in a Kotlin test name is written as a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| HttpStartPolicyTest.kt | unconfigured and held admission refuse then explicit ordinary or durable pending publication opens once | `http_call_admission::tests::unconfigured_and_held_admission_refuse_then_explicit_ordinary_or_durable_pending_publication_opens_once` | Ported unconfigured refusal, ordinary arm/open, terminal close and repeated-arm assertions. Held and pending-publication assertions are not applicable because pending launch was dropped. |
| HttpStartPolicyTest.kt | failed publication stays held until terminal cleanup and never admits a request | not applicable | dropped by the 2026-11-13 ruling. Pending-launch publication is removed. |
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

## HTTP admission

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| HttpCallAdmissionTest.kt | should consume a fenced first arm without reopening pending=false | `http_call_admission::tests::should_consume_a_fenced_first_arm_without_reopening_pending_false` | Ported fence, consumed first arm and repeated-arm failure. Pending publication assertion is removed with that API. |
| HttpCallAdmissionTest.kt | should consume a fenced first arm without reopening pending=true | not applicable | Pending launch and held admission were dropped. The ordinary variant above covers the surviving fence. |
| HttpCallAdmissionTest.kt | should preserve a completed fence between initial observation and arm pending=false | `http_call_admission::tests::should_preserve_a_completed_fence_between_initial_observation_and_arm_pending_false` | Adapted the beforeArm latch to holding the state mutex while the armer starts. The nonblocking fence finishes before releasing that mutex; arm then returns false and remains consumed. No publication callback survives. |
| HttpCallAdmissionTest.kt | should preserve a completed fence between initial observation and arm pending=true | not applicable | Pending launch and held admission were dropped. |
| HttpCallAdmissionTest.kt | held publication refuses without waiting then admits only after durable completion | not applicable | Pending publication was dropped. Existing-ticket reentry after close is separately covered by cloning a ticket in the retirement test. |
| HttpCallAdmissionTest.kt | Stop fences held publication without blocking or reopening admission | not applicable | Pending publication was dropped. Nonblocking ordinary Stop fencing is covered by the first-arm race test. |
| HttpCallAdmissionTest.kt | terminal close before held publication skips all publication work | not applicable | Pending publication was dropped. |
| HttpCallAdmissionTest.kt | retirement waits for a structured child after admission closes | `http_call_admission::tests::retirement_waits_for_a_structured_child_after_admission_closes` | Completed work drops immediately; request/child/reentry clones share one ticket. Close does not retire it; the waiter remains blocked until the child drops. Coroutine cancellation and thread interruption have no Rust counterpart. |
| ServerRunTest.kt | H1 real REST PUT remains admitted through engine stop and final call completion chunked=false | deferred | Deferred to the HTTP engine job (`KtorServer` and the router). Needs the HTTP engine, body handling, route harness and resource owner, all unported. The unit test covers only ticket retention, not real HTTP, the 503 status, `Connection: close`, the refusal envelope bytes, durable bytes or database-close ordering. |
| ServerRunTest.kt | H1 real REST PUT remains admitted through engine stop and final call completion chunked=true | deferred | Deferred to the HTTP engine job, as the chunked=false row; chunked body reception is outside this module. |
| ServerRunTest.kt | H2 real MCP proposal keeps the SSE GET and POST ordered through engine cancellation | deferred | Deferred to the MCP mount job, which needs the HTTP engine first. Needs the HTTP engine, MCP mount, proposal route harness and resource owner, all unported. Original coroutine identity/attribute observations are replaced by request-extension tickets when that harness is ported. |

Rust-only tests: `admit_racing_close_rechecks_the_phase_under_the_ledger_lock` pauses before the lock, closes, then
resumes and requires refusal with count zero; `an_admission_that_wins_close_stays_counted_until_its_last_clone_drops`
covers the opposite ordering; `force_fences_new_work_without_retiring_running_tickets_or_reopening` covers the queued-work
gate and monotonic terminal state; `poisoned_state_still_admits_and_retires_tickets_during_unwinding` covers poison recovery
and nonpanicking retirement during a work panic; `refusal_codes_and_messages_keep_the_http_contract` reads the two frozen
refusal values from `tests/fixtures/http-admission/refusals.tsv`. The poison test replaces the removed publication-panic
scenario: there is no surviving publication callback, but the same state lock must remain usable after poisoning.

Not ledgered here because their subject is another file: `KtorNeverStartedNativeTest` (all six tests call `assertDrained`,
a postcondition of `KtorServer.stop`) and `KtorCoroutineFailureNativeTest.kt:109` go to the HTTP engine job;
`ServerRunHookTest`'s held-PUT cases (they read `CallJobObservation` facts) go to the composition-root job (`Application`);
`ServerRunTest.kt:623` and `ServerRunOwnershipTest.kt:584` only check that admission is open before start. The companion,
desktop, managed and pending-launch tests and `StatusServiceFixture` use admission through dropped files.

`AdmissionError::AlreadyArmed` retains the IllegalStateException text. Kotlin's `KtorServer.arm` catch-all closes its ready
owner and rethrows the arm failure; the Rust server owner must similarly clean up and propagate this typed error. The
unexpected-phase check cannot fail through this API: the only failed initial transition targets are closed or forced.
`CallJobObservation`, its observer-registration error and `ORIGINAL_CALL_JOB_KEY` are Ktor-specific test/attribute plumbing;
this synchronous unit replaces Job identity and completion callbacks with one shared `Arc<Ticket>`. No HTTP request
extension integration is claimed here. Nothing in the Rust server interrupts threads, so the interrupt-preserving
barrier and test-cleanup arms have no counterpart. No JVM oracle is needed for static refusal vocabulary.
