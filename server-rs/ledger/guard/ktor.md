# Ledger: guard/ktor

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/`, in any package, that exercises a
file of this unit.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/GuardedAdminFacadeTest.kt | a username UNIQUE-constraint violation on insert maps to UsernameExists (not a 500), even past the preflight | `guarded_admin_facade::tests::a_username_unique_constraint_violation_on_insert_maps_to_username_exists_not_a_500_even_past_the_preflight` | ported over test-module fakes: the held users view misses the preflight and the transaction's `users().insert` returns `DuplicateUsername`. Kotlin mocks `checkManage`; `PolicyService` is concrete here, so an auth-off policy mints the grant. Also asserts the body's rollback decision `[false]` |
| frameworks/ktor/GuardedAdminFacadeTest.kt | hashes the placeholder password OUTSIDE the create transaction, so the write lock is not held across argon2 | `guarded_admin_facade::tests::hashes_the_placeholder_password_outside_the_create_transaction_so_the_write_lock_is_not_held_across_argon2` | ported, same anti-vacuity counts (one hash, none inside). Kotlin mocks `mintResetToken`; here the real `SetupService` runs over the fake views. Seen red when the hash moves into the transaction body |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | deferred | needs real in-memory SQLite: plainbase-guard has no `rusqlite` dev-dependency and `DatabaseFactory` is unported, so no public path opens an `AppDb` from this crate. The facade half runs over the fake as `guarded_admin_facade::tests::disable_user_sets_the_flag_and_revokes_the_sessions_in_one_committed_transaction`; `authenticate` after the revoke is not exercised |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | deferred | same blocker; the Kotlin test exists to prove a genuine rollback. The facade half runs over the fake as `guarded_admin_facade::tests::disable_user_returns_the_revoke_failure_so_the_transaction_rolls_back` (decision `[false]`, flag restored), seen red when the body swallows the revoke failure; the pre-existing session still authenticating afterwards (`DisableUserAtomicTest.kt:125`) is not exercised. SQLite rollback through a decorated scope is the store's `a_decorated_scopes_failure_rolls_back_the_prior_password_write` |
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
