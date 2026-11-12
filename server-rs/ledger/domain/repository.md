# Test ledger: plainbase-domain, module repository

Kotlin tests for the types declared in `ApiTokenRepository.kt`, `AuditRepository.kt`, `RoleRepository.kt`,
`SessionRepository.kt`, `SetupTokenRepository.kt`, `TransactionRunner.kt` and `UserRepository.kt`. Kotlin paths are
relative to `server/src/test/kotlin/com/plainbase/`. Test names are verbatim, except that an em dash is written as a
colon. Rust tests are in `crates/plainbase-domain/src/repository/`.

The ports are tested through their SQLDelight adapters and through the services that compose them. Neither is ported
yet, so only one Kotlin test exercises these files alone.

## Adapter tests (the store crate's real-SQLite suite)

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | insert then findById returns the row; an unknown id is null | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive stamps last-used and reports a row was updated; revoke sets revoked_at | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive is a no-op (false, no stamp) once the row is revoked: the TOCTOU-safe conditional | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive is a no-op (false) once the row is expired at the stamp instant | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive on an unknown id reports false | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | modeOf returns null once the row is expired at the query instant (the live active-predicate) | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | all() returns the inserted rows' metadata, ordered by created_at | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | the list metadata type exposes no secret_hash property (a future leak the return type forbids) | `api_token_repository::tests::the_list_metadata_type_exposes_no_secret_hash_property_a_future_leak_the_return_type_forbids` | Exercises `ApiTokenMeta` only. Kotlin reflects over properties; Rust checks the derived `Debug` field names |
| frameworks/sqldelight/SqlDelightAuditRepositoryTest.kt | record then recent returns the entry with no field loss (human + anonymous) | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightAuditRepositoryTest.kt | recent returns newest-first, capped at the limit | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightAuditRepositoryTest.kt | rows sharing a ts are ordered deterministically by id DESC (no nondeterministic tie-break) | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightRoleRepositoryTest.kt | upsert then roleOf returns the role; an unknown identity is null | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightRoleRepositoryTest.kt | upsert is insert-or-replace: a re-grant updates the role for the same identity | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightRoleRepositoryTest.kt | all returns every subject role row with no loss | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | insert then findByTokenHash returns the row; an unknown hash is null | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive grants an active session and slides idle_expires_at | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive is a no-op (false) once the session is revoked | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive is a no-op (false) once idle-expired | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive is a no-op (false) once absolute-expired, even within the idle window | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | revokeAllForUser revokes every active session for the user and none for others | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | prune deletes DEAD rows (revoked + absolute-expired + idle-expired) and keeps a live one | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SessionRepositoryTest.kt | prune deletes an idle-expired-but-not-absolute row (provably dead) and keeps a still-idle-valid one | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | markUsed returns true exactly once: single-use | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | markUsed returns false for an expired token | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | findByTokenHash round-trips purpose + user_id | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | prune deletes DEAD rows (used + expired) and keeps a live one | deferred | Needs the rusqlite adapter (plainbase-store) |
| frameworks/sqldelight/UserRepositoryTest.kt | inserting a duplicate username throws DuplicateUsernameException (the driver constraint is translated) | deferred | Needs the rusqlite adapter (plainbase-store); maps to `UserInsertError::DuplicateUsername` |
| frameworks/sqldelight/UserRepositoryTest.kt | inserting a distinct username succeeds | deferred | Needs the rusqlite adapter (plainbase-store) |

## Transaction-contract tests (the services that use `TransactionRunner`)

These pin the behavior the D2 design must keep: all-or-nothing, rollback on failure, early outcomes commit, hashing
outside the transaction. Four of these files (SetupServiceTest, LoginRaceDisableTest, RevokeAllOnPasswordChangeTest,
DisableUserAtomicTest) run on real in-memory SQLite.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/SetupServiceTest.kt | bootstrap creates a user + a builtin ADMIN grant and marks the token used | deferred | Needs `SetupService` (domain/service) and the store |
| domain/service/SetupServiceTest.kt | a second consume of the same token fails: single-use | deferred | Needs `SetupService` (domain/service) and the store |
| domain/service/SetupServiceTest.kt | a bootstrap consume with an already-taken username → UsernameExists (409), NOT a 500, and the token is not burned | deferred | Needs `SetupService` and the store; the rollback must be real, not a fake that commits on `Err` |
| domain/service/SetupServiceTest.kt | consumeBootstrap REJECTS a RESET token: no cross-purpose privilege escalation to a new ADMIN | deferred | Needs `SetupService` (domain/service) and the store |
| domain/service/SetupServiceTest.kt | consumeReset REJECTS a BOOTSTRAP token: purpose-bound symmetry can't regress | deferred | Needs `SetupService` (domain/service) and the store |
| domain/service/SetupServiceTest.kt | the argon2 hash is NOT run for a bogus/cross-purpose token, but IS for a valid one (fix E) | deferred | Needs `SetupService` (domain/service) |
| domain/service/SetupServiceTest.kt | a concurrent double-consume of one token admits exactly one (atomic markUsed + txn) | deferred | Needs `SetupService` and the store |
| domain/service/LoginServiceTest.kt | correct credentials → Success with a minted session (re-read inside the txn still enabled) | deferred | Needs `LoginService` (domain/service) |
| domain/service/LoginServiceTest.kt | disabled between the verify and the txn re-read → Disabled, no session (B2a) | deferred | Needs `LoginService` (domain/service); the held repository answers `find_by_username`, a decorated scope's `users()` answers the in-body re-read (D2 section 2) |
| domain/service/LoginServiceTest.kt | user vanished between the verify and the txn re-read → InvalidCredentials, no session (no existence leak) | deferred | Needs `LoginService` (domain/service); the held repository answers `find_by_username`, a decorated scope's `users()` answers the in-body re-read (D2 section 2) |
| domain/service/LoginServiceTest.kt | wrong password → InvalidCredentials, no session | deferred | Needs `LoginService` (domain/service) |
| domain/service/LoginServiceTest.kt | a disabled user → Disabled, and the dummy hash is still verified (timing parity) | deferred | Needs `LoginService` (domain/service) |
| domain/service/LoginServiceTest.kt | an unknown user → InvalidCredentials, and the dummy hash is verified exactly once (anti-enumeration) | deferred | Needs `LoginService` (domain/service) |
| domain/service/LoginRaceDisableTest.kt | a disable+revoke committed during the verify window leaves NO valid session for the user | deferred | Needs `LoginService`, `GuardedAdminFacade` and the store |
| domain/service/LoginRaceDisableTest.kt | a password change+revoke committed during the verify window leaves NO valid session for the user | deferred | Needs `LoginService`, `SetupService` and the store |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword revokes ALL of the user's sessions; a wrong current password leaves them intact | deferred | Needs `SetupService` and the store |
| domain/service/RevokeAllOnPasswordChangeTest.kt | consumeReset revokes ALL of the user's sessions | deferred | Needs `SetupService` and the store |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword rolls BOTH writes back when revoke fails: the old hash + the old sessions survive (B2b) | deferred | Needs `SetupService` and the store; fault injection decorates the scope, whose `sessions()` fails the revoke (D2 section 2) |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a user deleted between the verify and the txn body → UserNotFound, no rows mutated (B2b) | deferred | Needs `SetupService` and the store; the Kotlin call counter splits: the held repository answers the bare read, a decorated scope's `users().find_by_id` returns `None` (D2 section 2) |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a concurrent password change committed before the txn body → WrongCurrentPassword, the newer hash survives (B2b drift) | deferred | Needs `SetupService` and the store; the racing reset stays on the held repository's bare first read |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | deferred | Needs `GuardedAdminFacade` (plainbase-guard) and the store |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | deferred | Needs `GuardedAdminFacade` and the store; fault injection decorates the scope, whose `sessions()` fails the revoke (D2 section 2) |
| frameworks/ktor/DisableUserAtomicTest.kt | a non-existent userId returns false without opening a transaction | deferred | Needs `GuardedAdminFacade`; the shared fake runner must count begins |
| frameworks/ktor/GuardedAdminFacadeTest.kt | a username UNIQUE-constraint violation on insert maps to UsernameExists (not a 500), even past the preflight | deferred | Needs `GuardedAdminFacade` (plainbase-guard); the held repository misses the preflight, a decorated scope's `users().insert` returns `DuplicateUsername` |
| frameworks/ktor/GuardedAdminFacadeTest.kt | hashes the placeholder password OUTSIDE the create transaction, so the write lock is not held across argon2 | deferred | Needs `GuardedAdminFacade`; the shared fake runner must expose an inside flag |

## Files that only use these types as inputs

Found by `rg -l` for the seven files' type names under `server/src/test` and `server/src/nativeTest`. They test other
units and are not rows here.

- domain/service (ported with their services): ApiTokenServiceTest, AgentDirectCommitDecisionTest,
  CheckApproveMatrixTest, ConcurrentRevokeSessionTest, DiscussionPolicyTest, DiscussionWriterTest,
  IndexBuilderCheckpointTest, IndexHarness, PolicyServiceTest, ProposalAuthorLabelerTest, SecretHygieneTest,
  SessionServiceTest.
- frameworks/ktor (plainbase-guard and plainbase-http): AdminTokenRoutesTest, AdminUserCrudTest,
  AgentDirectCommitAuthzRouteTest, AuthMatrixTest, AuthRouteHarness, BearerExemptCsrfTest, BodyCredentialGateTest,
  CookieRefusal421Test, CreateApplyDifferentialTest, CsrfTest, DiscussionRoutesTest, FacadeGuardTest,
  GuardedDiscussionFacadeTest, LoginFlowTest, ProposalApplyAuthzRouteTest, ProposalAuthzRouteTest,
  ProposalContentPolicyTest, ProxyAuthRouteTest, ProxyCsrfRouteTest, ProxyRoleDenyByDefaultTest, ReadAuthzRouteTest,
  RootPinRestTest, RootPolicyAuthzMatrixTest, SessionFlowTest, SetupMediaAdmissionTest, TypedPageCreateTest,
  WireTypeGoldenTest, WriteAuthzOrderAndAuditOnceTest.
- frameworks/mcp (plainbase-http): McpFacadeIdentityTest, McpHarness.
- frameworks/local (plainbase-local): CompanionAttachmentTest, CompanionClientIsolationObservation,
  CompanionProtectedRoutingTest.
- frameworks/cli and the root package (plainbase-cli): GrantRoleCommandTest, ServerRunTest.
- frameworks/koin (not applicable, Koin is dropped): DiscussionConfigWiringTest, RepositoryModuleWiringTest.
- nativeTest (the native tier is dropped; scenarios move with their units): ServerLifecycleLauncher,
  frameworks/cli/MintTokenCommandNativeTest, frameworks/ktor/AgentDirectCommitNativeTest, BearerExtractionTest,
  NativeRestWiring, ProposalDtoNativeTest, TokenAntiEnumerationTest.
