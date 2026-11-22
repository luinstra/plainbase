# Ledger: guard/ktor

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/`, in any package, that exercises a
file of this unit.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/GuardedAdminFacadeTest.kt | a username UNIQUE-constraint violation on insert maps to UsernameExists (not a 500), even past the preflight | `guarded_admin_facade::tests::a_username_unique_constraint_violation_on_insert_maps_to_username_exists_not_a_500_even_past_the_preflight` | ported over test-module fakes: the held users view misses the preflight and the transaction's `users().insert` returns `DuplicateUsername`. Kotlin mocks `checkManage`; `PolicyService` is concrete here, so an auth-off policy mints the grant. Also asserts the body's rollback decision `[false]` |
| frameworks/ktor/GuardedAdminFacadeTest.kt | hashes the placeholder password OUTSIDE the create transaction, so the write lock is not held across argon2 | `guarded_admin_facade::tests::hashes_the_placeholder_password_outside_the_create_transaction_so_the_write_lock_is_not_held_across_argon2` | ported, same anti-vacuity counts (one hash, none inside). Kotlin mocks `mintResetToken`; here the real `SetupService` runs over the fake views. Seen red when the hash moves into the transaction body |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | `guarded_admin_facade::tests::success_disable_sets_the_flag_and_every_pre_existing_session_fails_authenticate_no_valid_session_survives` | ported on a real SQLite app database: a temp file (Kotlin uses in-memory SQLite) whose tables come from the DDL of the six auth `.sq` sources, the store's user, session, setup-token, role, API-token and audit repositories, `AppDb` as the transaction runner, the real setup and session services, and `plainbase-security`'s minters, token hasher and Argon2 at Kotlin's fast parameters (m=256, t=1). Kotlin mocks the policy, roles, tokens and audit; an auth-off policy over the store's repositories runs instead. Same inputs (bootstrap `alice` with `pw`, two sessions) and assertions, the `authenticate` checks at `:94-95` included. Seen red at the first post-disable `authenticate` when the body drops the revoke. The fake-runner twin `disable_user_sets_the_flag_and_revokes_the_sessions_in_one_committed_transaction` stays as an extra: it also asserts the single commit decision |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | `guarded_admin_facade::tests::rollback_a_failure_after_set_disabled_leaves_the_user_still_enabled_and_sessions_still_valid_all_or_nothing` | ported on the same real SQLite fixture. Kotlin's `ThrowingRevokeRepo` decorates the session service's held repository, which joins the transaction through the driver's ThreadLocal connection; the Rust facade revokes through the unit of work's sessions, so the fault is a `TransactionRunner` over `AppDb` whose scope's `revoke_all_for_user` fails. Kotlin's `shouldThrow<RuntimeException>` is `ServiceError::Internal` with the message `injected revoke failure`. Seen red three ways: the body swallows the revoke failure (`unwrap_err` on `Ok(true)`); the flag written outside the transaction (the still-enabled assertion, `:124`); the revoke committed outside the transaction (the still-authenticates assertion, `:125`). The fake-runner twin `disable_user_returns_the_revoke_failure_so_the_transaction_rolls_back` stays as an extra |
| frameworks/ktor/DisableUserAtomicTest.kt | a non-existent userId returns false without opening a transaction | `guarded_admin_facade::tests::a_non_existent_user_id_returns_false_without_opening_a_transaction` | ported over the fake runner, same id `no-such-user`; the pre-check answers before the store is involved. Also asserts zero begins, which Kotlin only states in the name |
| frameworks/ktor/AdminUserCrudTest.kt | an Admin creates a user (with a role + a one-time reset token), lists, disables, and resets | deferred | HTTP round trip through the admin routes and the Ktor auth route harness, neither ported; the facade calls behind it are `create_user`, `list_users`, `disable_user` and `reset_user` |
| frameworks/ktor/AdminUserCrudTest.kt | a non-Admin (editor) → 403 on admin user CRUD | deferred | the 403 is the route funnel's answer to the facade's `Denied`; needs the route harness |
| frameworks/ktor/AdminUserCrudTest.kt | creating a user with a taken username → 409 username_exists | deferred | the 409 is the route's mapping of `UsernameExists` from the preflight; needs the route harness |
| frameworks/ktor/AdminUserCrudTest.kt | an unknown role is rejected without creating the user | deferred | the 400 is the route's request validation before the facade; the follow-up list is `list_users`. Needs the route harness |
| frameworks/ktor/AdminUserCrudTest.kt | disabling or resetting a nonexistent user returns 404 | deferred | the 404s are the route's mapping of `disable_user` returning false and `reset_user` returning `None`; needs the route harness |
| frameworks/ktor/AdminTokenRoutesTest.kt | mint → list (no secret in the list) → revoke | deferred | HTTP round trip through the admin token routes and the Ktor auth route harness, neither ported; the facade calls behind it are `mint_token`, `list_tokens` and `revoke_token` |
| frameworks/ktor/AdminTokenRoutesTest.kt | a non-admin (viewer) → 403 on mint | deferred | the 403 is the route funnel's answer to the `Denied` that `mint_token`'s manage check returns under an enforced policy; needs the route harness |
| frameworks/ktor/AdminTokenRoutesTest.kt | mint rejects a blank label and unknown mode | deferred | the 400s are the route's request validation before the facade; the follow-up empty list is `list_tokens`. Needs the route harness |
| frameworks/ktor/AdminTokenRoutesTest.kt | role grant rejects blank subject fields and an unknown role | deferred | the 400s are the route's request validation before the facade; the follow-up lists are `list_roles`. Needs the route harness |
| frameworks/ktor/AdminTokenRoutesTest.kt | the audit read returns recent decision rows | deferred | the allowed MANAGE row comes from `mint_token`'s manage check and is read back through `recent_audit`; needs the route harness |
| frameworks/ktor/AdminTokenRoutesTest.kt | role list + grant | deferred | `grant_role` then `list_roles` through the admin role routes; needs the route harness |
| frameworks/ktor/AdminTokenRoutesTest.kt | the token surface is reachable under a PROXY harness too (mode-independent) | deferred | `list_tokens` behind the proxy principal source; needs the route harness and the proxy extraction, neither ported |

Not rows: `domain/service/LoginRaceDisableTest.kt` writes the disable shape inline and its subject is the login (ported in
the domain ledger); `domain/service/IndexCollaboratorAuthorityTest.kt` only lists `AdminFacade.kt` in a source inventory;
`frameworks/ktor/RestHarness.kt` and `nativeTest/frameworks/ktor/NativeRestWiring.kt` are harnesses that construct the
facade. These use an `/api/v1/admin/*` route only as a gated or mutating target for another subject:
`frameworks/ktor/ProxyRoleDenyByDefaultTest.kt` (the proxy principal's deny-by-default role lookup),
`ProxyAuthRouteTest.kt` and `nativeTest/frameworks/ktor/ProxyAuthNativeTest.kt` (proxy identity and secret extraction),
`ProxyCsrfRouteTest.kt` (the proxy CSRF double-submit), `BodyCredentialGateTest.kt` (the blank-field 400 before any
service), `PublicAllowlistLetsLoginThroughTest.kt` (the public allowlist and proxy-mode 404s),
`nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt` (the auth DTO encodings),
`frameworks/local/CompanionProtectedRoutingTest.kt` and `CompanionClientIsolationObservation.kt` (companion routing and
authority); `ChokePointArchitectureTest.kt` scans route sources and never names the facade.

## TreeJsonCache

The Kotlin tests below are deferred. The Rust-only tests in
`tree_json_cache.rs` cover reuse of memoized bytes, invalidation after an equal-content index
publication, registry rank and empty startup folders, and hiding carried content when availability
changes independently. Removing availability identity from the key makes
`an_availability_only_publication_invalidates_the_carried_tree` fail with stale `available: true`.

`TreeJsonCache::current` returns a typed JSON encoding error. In Kotlin, the `StatusPages`
`exception<Throwable>` handler at `KtorServer.kt:605-614` logs the error and sends the HTTP 500
`internal_error` envelope.

The Rust cache tests supply snapshots directly. The Kotlin test `tree JSON is memoized per snapshot
and invalidated by a rescan (§C4)` (`RestRoutingTest.kt:163`) is the one to port to cover
`TreeJsonCache::new` with a real index builder. It checks that a rescan produces a new cached string
with the same contents. A cache that captured the initial snapshot in `new` would fail the identity check.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/MultiRootRuntimeTest.kt | the tree's `primary` flag is the REGISTRY's primary, never the list's first entry | deferred | `MultiRootRuntimeTest.kt:94` needs application wiring for the tree route and the multi-root REST harness. Cache coverage is `the_initial_index_lists_empty_roots_in_registry_rank`, which checks `zeta`, then `docs`, with `primary` false, then true. |
| frameworks/ktor/RootPolicyAuthzMatrixTest.kt | ... and it is ON THE WIRE, per root: without it the SPA offers Edit/New on a root whose every write 403s | deferred | `RootPolicyAuthzMatrixTest.kt:500` needs the REST conformance harness. `the_initial_index_lists_empty_roots_in_registry_rank` checks writable and read-only roots. `an_availability_only_publication_invalidates_the_carried_tree` checks that a down writable root still emits `editable: true`. |
| RootWiringArchitectureTest.kt | every `registry.isPrimary(...)` call site is ledgered: the projection may ask, a per-root fold may not | deferred | `RootWiringArchitectureTest.kt:216` counts the one `isPrimary` call in `TreeJsonCache.kt` and checks the full source inventory. The architectural census belongs with the `RootStoreFactory` wiring. |

Existing deferred rows and their cache coverage

- `RestRoutingTest.kt:163` (`domain/root.md:66`, `domain/service.md:1048`). `a_new_page_snapshot_with_equal_content_rebuilds_the_memo` checks reuse and equal bytes with a new identity after a snapshot swap.
- `MultiRootRuntimeTest.kt:77` (`protocol/protocol.md:285`). `the_initial_index_lists_empty_roots_in_registry_rank` checks configured order and availability for both listed roots.
- `MultiRootRuntimeTest.kt:108` (`domain/service.md:1050`). `the_initial_index_lists_empty_roots_in_registry_rank` checks omitted display names. `an_availability_only_publication_invalidates_the_carried_tree` checks the configured `Archive` label and the `/archive` URL.
- `MultiRootRuntimeTest.kt:228` (`domain/service.md:1051`). `an_availability_only_publication_invalidates_the_carried_tree` checks that a carried root remains listed with `available: false` and an empty subtree.
- `RestGoldenTest.kt:127` (`domain/service.md:1045`, `protocol/protocol.md:349`). `the_initial_index_lists_empty_roots_in_registry_rank` pins compact root and folder JSON, including flags and URLs, for empty startup folders. The populated fixture remains part of the REST golden.
- `RestApiNativeTest.kt:39` (`domain/service.md:1052`). `the_initial_index_lists_empty_roots_in_registry_rank` checks the `docs` entry and the `folder` tag. The native REST test checks the populated `guides` child and its URL through the route.
