# Ledger: http/ktor

One row per Kotlin test that exercises these files. An em dash in a Kotlin test name is written as a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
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
