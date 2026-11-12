# Test ledger: plainbase-domain, module repository

Kotlin tests for the types declared in `ApiTokenRepository.kt`, `AuditRepository.kt`, `RoleRepository.kt`,
`SessionRepository.kt`, `SetupTokenRepository.kt`, `TransactionRunner.kt` and `UserRepository.kt`. Kotlin paths are
relative to `server/src/test/kotlin/com/plainbase/`. Test names are verbatim, except that an em dash is written as a
colon. Rust tests are in `crates/plainbase-domain/src/repository/`, except the transaction-contract ports, which are in
`crates/plainbase-domain/src/service/`.

The ports are tested through their SQLDelight adapters and through the services that compose them. The adapters are not
ported yet, so only one Kotlin test exercises these files alone. The auth services are ported, and their
transaction-contract tests run over an in-test fake store.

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
DisableUserAtomicTest) run on real in-memory SQLite in Kotlin.

The Rust ports of the SetupServiceTest, LoginServiceTest, LoginRaceDisableTest and RevokeAllOnPasswordChangeTest rows run
over `FakeStore` in `service::setup_service::tests`, not SQLite: a transaction body works on a copy of the state that
replaces it only on commit, one transaction at a time, and a bare call on the thread holding the transaction fails.
Atomicity and locking on real SQLite stay the store crate's to prove (D2 section 2). The per-test reasons are in
`ledger/domain/service.md`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/SetupServiceTest.kt | bootstrap creates a user + a builtin ADMIN grant and marks the token used | `service::setup_service::tests::bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | a second consume of the same token fails: single-use | `service::setup_service::tests::a_second_consume_of_the_same_token_fails_single_use` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | a bootstrap consume with an already-taken username → UsernameExists (409), NOT a 500, and the token is not burned | `service::setup_service::tests::a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned` | ported over `FakeStore`, whose rollback is real (the body's copy is dropped); also asserts the commit decisions `[true, false, true]` |
| domain/service/SetupServiceTest.kt | consumeBootstrap REJECTS a RESET token: no cross-purpose privilege escalation to a new ADMIN | `service::setup_service::tests::consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | consumeReset REJECTS a BOOTSTRAP token: purpose-bound symmetry can't regress | `service::setup_service::tests::consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | the argon2 hash is NOT run for a bogus/cross-purpose token, but IS for a valid one (fix E) | `service::setup_service::tests::the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | a concurrent double-consume of one token admits exactly one (atomic markUsed + txn) | `service::setup_service::tests::a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn` | ported over `FakeStore`, two real threads |
| domain/service/LoginServiceTest.kt | correct credentials → Success with a minted session (re-read inside the txn still enabled) | `service::login_service::tests::correct_credentials_success_with_a_minted_session_re_read_inside_the_txn_still_enabled` | ported over `FakeStore` |
| domain/service/LoginServiceTest.kt | disabled between the verify and the txn re-read → Disabled, no session (B2a) | `service::login_service::tests::disabled_between_the_verify_and_the_txn_re_read_disabled_no_session_b2a` | ported; the held repository answers `find_by_username`, the `Injecting` scope's `users().find_by_id` answers the in-body re-read (D2 section 2) |
| domain/service/LoginServiceTest.kt | user vanished between the verify and the txn re-read → InvalidCredentials, no session (no existence leak) | `service::login_service::tests::user_vanished_between_the_verify_and_the_txn_re_read_invalid_credentials_no_session_no_existence_leak` | ported as the row above, the re-read answering `None` |
| domain/service/LoginServiceTest.kt | wrong password → InvalidCredentials, no session | `service::login_service::tests::wrong_password_invalid_credentials_no_session` | ported over `FakeStore` |
| domain/service/LoginServiceTest.kt | a disabled user → Disabled, and the dummy hash is still verified (timing parity) | `service::login_service::tests::a_disabled_user_disabled_and_the_dummy_hash_is_still_verified_timing_parity` | ported over `FakeStore` |
| domain/service/LoginServiceTest.kt | an unknown user → InvalidCredentials, and the dummy hash is verified exactly once (anti-enumeration) | `service::login_service::tests::an_unknown_user_invalid_credentials_and_the_dummy_hash_is_verified_exactly_once_anti_enumeration` | ported over `FakeStore` |
| domain/service/LoginRaceDisableTest.kt | a disable+revoke committed during the verify window leaves NO valid session for the user | `service::login_service::tests::a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user` | ported over `FakeStore`; the adversary is the disable shape written inline (`set_disabled` and `revoke_all_for_user_in` in one transaction), so it needs no `GuardedAdminFacade` |
| domain/service/LoginRaceDisableTest.kt | a password change+revoke committed during the verify window leaves NO valid session for the user | `service::login_service::tests::a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user` | ported over `FakeStore` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword revokes ALL of the user's sessions; a wrong current password leaves them intact | `service::setup_service::tests::change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact` | ported over `FakeStore` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | consumeReset revokes ALL of the user's sessions | `service::setup_service::tests::consume_reset_revokes_all_of_the_users_sessions` | ported over `FakeStore` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword rolls BOTH writes back when revoke fails: the old hash + the old sessions survive (B2b) | `service::setup_service::tests::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b` | ported; fault injection decorates the scope, whose `sessions()` fails the revoke (D2 section 2) |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a user deleted between the verify and the txn body → UserNotFound, no rows mutated (B2b) | `service::setup_service::tests::a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b` | ported; the Kotlin call counter splits: the held repository answers the bare read, the `Injecting` scope's `users().find_by_id` returns `None` (D2 section 2) |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a concurrent password change committed before the txn body → WrongCurrentPassword, the newer hash survives (B2b drift) | `service::setup_service::tests::a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift` | ported; the racing reset stays on the held repository's bare first read |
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

## DirtyPage, Proposal, Retirement, RootTopology and UrlAlias repositories

Kotlin tests for the types declared in `DirtyPageRepository.kt`, `ProposalRepository.kt`, `RetirementRepository.kt`,
`RootTopologyRepository.kt` and `UrlAliasRepository.kt`. Same conventions as above. No Kotlin test exercises these
files alone: every one below asserts a port contract through the SQLDelight adapter, so none is ported here. The Rust
files carry Rust-only tests for the stored enum names (`dirty_page_repository::tests`, `proposal_repository::tests`)
and for the two null objects (`retirement_repository::tests::no_retirements_retires_nothing_and_mints_nothing`,
`root_topology_repository::tests::no_topology_records_nothing_and_never_trusts`); they have no Kotlin counterpart.

Found by `rg -l` under `server/src/test` and `server/src/nativeTest` for the five port names, their row and enum types,
`NoRetirements`, `NoTopology`, and every port method name (`applyProofs`, `observeBinding`, `dropShadowed`,
`claimApplying`, `markApplied`, `rebaseToPending`, `isDirty`, `gitHead`, and the rest).

### Adapter tests (the store crate's real-SQLite suite)

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | mark/all/get round-trip the root | deferred | Needs the rusqlite `DirtyPageRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | get/clear are root-scoped: the same id under another root is a different journal key | deferred | Needs the rusqlite `DirtyPageRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | isDirty is root-scoped: the same relative path under another root does not match | deferred | Needs the rusqlite `DirtyPageRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | malformed, future-version, and invalid-binding snapshots all fail closed and can never earn trust | deferred | Needs the rusqlite `RootTopologyRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | the ERROR level does not change what observeBinding RETURNS: Unreadable whether the level is off or on | deferred | Needs the rusqlite `RootTopologyRepository` adapter (plainbase-store) and a tracing capture |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | a manifest from the previous binding cannot promote the currently configured binding | `crates/plainbase-domain/src/root/binding_latch.rs` `a_manifest_from_the_previous_binding_cannot_promote_the_currently_configured_binding` | ported with `BindingLatch`: the test runs `BindingLatch.proven` over its own in-memory `RecordingTopologyRepository`, not the SQLDelight adapter. See `ledger/domain/root.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | register/find round-trip and aliases() | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | a cross-root target round-trips its OWN root, not the alias path's root (C2) | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | chain-collapse on write: after two moves both old paths point at the page id, one hop each | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | re-registering a path re-points it (one row per rooted path) | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | re-pointing an alias to a target in a DIFFERENT root carries the new target_root (FIX BLOCKING 1) | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | the same alias path in two roots is two independent rows (per-root URL space, C2) | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | canonical-shadow drop: the shadowed alias is removed and recorded as a redirect_conflict issue | deferred | Needs the rusqlite `UrlAliasRepository` and `IdMapRepository` adapters (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | dropShadowed only drops its own root's row (a cross-root canonical never sheds another root's alias) | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | dropShadowed is null when no alias claims the canonical path | deferred | Needs the rusqlite `UrlAliasRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | binary at rest: every stored url_alias.id is exactly 16 bytes (direct SQL, below the adapter) | deferred | Needs the rusqlite `UrlAliasRepository` adapter and raw SQL access (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | a fresh insert lands the current primary root='docs' (the domain row stays root-blind until C4) | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | a stored proposal round-trips every column (proposed_content byte-identical) | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | all() returns proposals newest-first, stable for same-millis inserts via the id DESC tie-break | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | reject flips PENDING -> REJECTED once; a second reject of the now-terminal row returns false | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | reconcileApplyingToPending returns an APPLYING row to PENDING and leaves terminal rows untouched | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | claimApplying is a CAS: a PENDING row claims once, then a re-claim of the now-APPLYING row returns false | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markApplied flips APPLYING -> APPLIED once, stamping commit/reason/approver; a second markApplied is false | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markApplied with a NULL approver pair stamps APPLIED with approver columns NULL (the recovery shape) | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markConflicted and markFailed flip APPLYING -> terminal once; a second call is false | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | failConflicted flips CONFLICTED -> FAILED once; false on a non-CONFLICTED row | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | rebaseToPending flips CONFLICTED -> PENDING once, re-pinning base/diff + leaving proposed_content byte-identical | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markPendingFromApplying flips APPLYING -> PENDING once (per-row); false on a non-APPLYING row | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalRepositoryTest.kt | allApplying returns only APPLYING rows with full proposed_content + pageId | deferred | Needs the rusqlite `ProposalRepository` adapter (plainbase-store) |
| frameworks/sqldelight/ProposalStatusCasTest.kt | two concurrent claimApplying calls: exactly one wins, the row ends APPLYING | deferred | Needs the rusqlite `ProposalRepository` adapter on a file database (plainbase-store) |
| frameworks/sqldelight/RetirementCrossRootIsolationTest.kt | retiring (main, X) reaps only main's dirty_page + page_checkpoint rows; extra's same-id rows survive | deferred | Needs the rusqlite `RetirementRepository` adapter (plainbase-store) and an inferred-proof test mint (absence pass `test-mint`) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | byte identity at one occurrence: every record renders exactly the text the in-transaction call wrote | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | dedupe suffix: proofs sharing one key render ONE line carrying the occurrence count | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | refusal summing: several partial refutations of one root and source render one SUMMED line | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | cap overflow: the budget is JOINT across notes and refusals, and the overflow is announced | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | null-token staleness is dropped at ACCUMULATION, so it never spends a budget slot | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | a rolled-back transaction emits nothing, and the same batch that commits emits its records | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | levels off at CONSTRUCTION accumulate nothing, even when the level is turned on inside the transaction | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | emission order: notes, then refusal totals, then the overflow notice, then the pass summary | deferred | Needs the rusqlite `RetirementRepository` adapter and its deferred proof log (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a real accepted proof retires the rooted binding, deletes recovery state, and leaves authority reads read-only | deferred | Needs the rusqlite `RetirementRepository` and `IdMapRepository` adapters (plainbase-store) |
| perf/WriteLockHoldProbeTest.kt | H2 surviving applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction (plainbase-store) |
| perf/WriteLockHoldProbeTest.kt | H2-full covers-full applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction (plainbase-store) |
| perf/WriteLockHoldProbeTest.kt | H3a stale applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction (plainbase-store) |
| perf/WriteLockHoldProbeTest.kt | H3b stale applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction (plainbase-store) |
| perf/WriteLockHoldProbeTest.kt | H4 witnessed applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction (plainbase-store) |

Native tests whose subject is one of these ports. The native tier is dropped, but these scenarios assert the port
contract (a bind revokes a proof; nothing logs inside the transaction), so they move to the store crate:

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| nativeTest frameworks/sqldelight/BindRevokesProofNativeTest.kt | unchanged confirmation revokes an epoch proof without changing observation or recovery state | deferred | Needs the rusqlite `RetirementRepository` and `IdMapRepository` adapters (plainbase-store) |
| nativeTest frameworks/sqldelight/BindRevokesProofNativeTest.kt | a re-bind revokes a proof minted before it - the re-created binding and its dirty_page recovery row survive | deferred | Needs the rusqlite `RetirementRepository`, `IdMapRepository` and `DirtyPageRepository` adapters (plainbase-store) |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a stale proof | deferred | Needs the rusqlite `RetirementRepository` adapter and a blocking tracing sink (plainbase-store) |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a revoke | deferred | Needs the rusqlite `RetirementRepository` adapter and a blocking tracing sink (plainbase-store) |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a binding change | deferred | Needs the rusqlite `RootTopologyRepository` adapter and a blocking tracing sink (plainbase-store) |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a corrupt at-risk snapshot | deferred | Needs the rusqlite `RootTopologyRepository` adapter and a blocking tracing sink (plainbase-store) |

### Retirement contract tests through the absence world

These call `applyProofs` (or drive a pass into it) on a real SQLite store and assert its result: the freshness
compares, the cross-root and binding re-reads, the witness refutation, the standing gate, the advances early return
and the checkpoint compare. They need the store and the `AbsenceWorld` harness, which builds an `IndexBuilder`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/AbsenceAuthorityTest.kt | path reuse preserves the old permalink: a DIFFERENT page at the same path takes a fresh id, the tombstone stands | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` (plainbase-testkit, with `IndexBuilder`) |
| domain/service/AbsenceAuthorityTest.kt | a revocation committed BEFORE the reap transaction yields ZERO deletes | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | a proof minted for root A cannot retire anything in root B - no cross-root replay | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | a live X in root B does NOT refute root A's retirement of X - the per-root witness (R11 wedge-fix) | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | SEEING the page refutes an INFERRED absence, and refutes a CAUSED one NOT AT ALL - the fault line is the source | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | a proof whose binding no longer carries that id retires NOTHING - the page at that path is someone else's now | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | an advances-only call (no proofs) still runs the transaction and lands the checkpoint - the widened early return | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` |
| domain/service/AbsenceAuthorityTest.kt | an advance whose token matches lands; one whose token was revoked does not - the same compare a proof rides | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` |
| domain/service/AbsenceAuthorityTest.kt | gitHead round-trips through upsert - a later advance overwrites the recorded head | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` |
| domain/service/GitAbsenceConvergenceTest.kt | force-retiring a hidden git deletion lets the retained checkpoint advance | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`) |
| domain/service/GitAbsenceConvergenceTest.kt | a revoke from OUTSIDE the pass drops the git proof AND its advance in the same transaction | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`) |
| domain/service/GitAbsenceConvergenceTest.kt | a root marked UNAVAILABLE after the scan drops the git proof AND withholds its advance - a lost root has no standing | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`) |
| domain/service/GitAbsenceConvergenceTest.kt | a mark landing between the CALL and the apply TRANSACTION still drops the proof - standing is read inside the boundary | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`); pins the in-transaction `unavailable_now` read |
| domain/service/AbsenceInterleavingHarnessTest.kt | C5.1 confirmation advances freshness before stale proof apply, with a positive reap control | deferred | Needs the rusqlite `RetirementRepository` and `IdMapRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceInterleavingHarnessTest.kt | EPOCH provenance - the stale-discard line names EPOCH | deferred | Needs the rusqlite `RetirementRepository` and its deferred proof log (plainbase-store), `AbsenceWorld` and the absence pass |
| domain/service/AbsenceInterleavingHarnessTest.kt | CONTROL ($source) - with NO event injected the pass DOES reap; without this the matrix passes vacuously | deferred | Two cells (EPOCH, GIT). Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass |
| domain/service/AbsenceInterleavingHarnessTest.kt | $source: $event at $boundary reaps NOTHING - evidence gathered before it authorizes nothing after | deferred | Thirty cells (2 sources x 5 boundaries x 3 events). The apply-side compares and standing gate are what save the REBIND, WATCHER_BREAK at ON_APPLY_ENTRY and AVAILABILITY_MARK cells. Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass |

### Files that only use these types as inputs

Found by the same search. They test other units (the call into one of these ports is setup or a fixture value) and are
not rows here.

- domain/service (ported with `IndexBuilder`, the absence pass, `WritePipeline`, `ProposalService` and search):
  the other tests of AbsenceAuthorityTest, GitAbsenceConvergenceTest and AbsenceInterleavingHarnessTest (CARRY),
  AbsenceClassifierTest, AbsenceWorld, DiscussionPageResolverTest, EpochMintRestoreRaceTest,
  IndexBuilderCheckpointTest, IndexBuilderMultiRootTest, IndexBuilderReindexTargetedTest,
  IndexCollaboratorAuthorityTest, IndexHarness, IndexIdentityAssignmentsTest, IndexPublicationStateTest,
  IndexSourceReaderIssueBufferingTest, ProposalServiceTest, RequireDistinctIdsTest, RootDeleteAuthorityTest,
  SearchRetirementReclaimConcurrencyTest, SearchRetirementRecoveryTest, SearchRetirementTargetedTest,
  SearchRetirementWorld, WritePipelineReconcileTest.
- domain/root: ObservationEpochTest (a hand-written `RetirementRepository` fake as fixture).
- frameworks/sqldelight (plainbase-store, other adapters and migrations): AppDbMigrationTest, the other tests of
  SqlDelightIdMapRepositoryTest.
- frameworks/objectstore: ObjectAbsenceWorld, ObjectListReadCompletenessTest, ObjectListRebindBetweenPollAndMintTest,
  ObjectPollDirtyLiveCheckTest.
- frameworks/ktor and frameworks/mcp (plainbase-guard and plainbase-http): AbsenceUnverifiedWireTest, AdminRouteTest,
  AgentDirectCommitAuthzRouteTest, McpErrorContainmentTest, McpHarness, MultiRootRuntimeTest,
  ProposalApplyAuthzRouteTest, ProposalContentPolicyTest, ProposalGoldenTest, ProposalRouteTest, RestHarness,
  RootPolicyAuthzMatrixTest, WriteGoldenTest, WriteRouteTest.
- frameworks/runtime, frameworks/cli, frameworks/discussion and the root package (plainbase-cli and others):
  IndexRuntimeFactoryTest, LostDataDirRecoveryTest, DiscussionReparseInterleavingTest, ServerRunTest,
  ChokePointArchitectureTest, RuntimeCompositionArchitectureTest.
- perf: the other tests of WriteLockHoldProbeTest (CAL-LONG-HOLD, H1, C2 spot-check).
- frameworks/koin (not applicable, Koin is dropped): ContentModuleWiringTest, IndexModuleWiringTest,
  RepositoryModuleWiringTest, SearchModuleWiringTest, ThemeDataDirExclusionTest.
- nativeTest (the native tier is dropped; scenarios move with their units): acceptance/Phase1AcceptanceNativeTest,
  domain/service/IndexBuilderNativeTest, WritePipelineNativeTest, frameworks/cli/ForceRetireCommandNativeTest,
  frameworks/ktor/NativeRestWiring, ProposalDtoNativeTest, frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest,
  frameworks/runtime/ContentRepositoriesNativeTest, frameworks/search/SearchRetirementWiringNativeTest,
  frameworks/sqldelight/AppDbMigrationNativeTest, SearchRetirementQueriesNativeTest.

## IdMap repository

Kotlin tests for the types declared in `IdMapRepository.kt` (`IdMapRepository`, `IdBinding`, `ClaimantState`,
`Supersession`, `BindOutcome`). Same conventions as above. Found by `rg -l` under `server/src/test` and
`server/src/nativeTest` for those five names, `mayDisplace`, and every port method name (`claimantState`,
`confirmUnchangedBindings`, `rootsHoldingId`, `retiredRootsHoldingId`, `retiredAt`, `bindingInRoot`,
`retiredUnboundIds`, `isRetiredUnbound`, `retiredBindings`, `markMaterialized`).

Only `BindingVisibilityTest` exercises this file without the store: its `Supersession.mayDisplace` rows are ported here,
and its `isLive` and `isOwner` rows are ported in `service/binding_visibility.rs` (see the Supersession gate section
below), including the two rows that also assert `mayDisplace`, which are ported whole. Every other test below asserts a
port contract through `SqlDelightIdMapRepository`, so it is deferred to the store crate.

Already recorded elsewhere, not repeated here: the `SqlDelightIdMapRepositoryTest` row "a real accepted proof retires the
rooted binding, deletes recovery state, and leaves authority reads read-only" and both `BindRevokesProofNativeTest` rows
(earlier in this file); the seven `SqlDelightIdMapRepositoryTest` issue rows ("every IdentityIssue variant survives the
record/issues round-trip", "a path_collision keeps the NFD loser's raw name verbatim: never normalized back into
keptPath", "recording the same issue twice keeps one row (re-running adopt never grows the list)", "the natural key
distinguishes roots: the same paths under different roots are two issue rows", "re-recording an issue whose message
changed refreshes it: one row, current guidance", "dedup holds for variants with absent key columns (the SQLite
NULL-distinct-in-UNIQUE trap)", "other_root is the sentinel for EVERY surviving kind: none of them names a second root
(direct SQL)") in `ledger/domain/model.md`; and AbsenceInterleavingHarnessTest's "C5.1 confirmation advances freshness
before stale proof apply, with a positive reap control" (earlier in this file).

The Rust file also carries two Rust-only tests with no Kotlin counterpart:
`id_map_repository::tests::an_ineligible_witnessed_incumbent_is_not_supersedable` (the `mayDisplace` control for
"an ineligible incumbent remains an identity owner but is not supersedable", with a control showing the eligibility arm
is what refuses; the row is ported whole in `binding_visibility`) and `id_map_repository::tests::the_port_is_object_safe`.

### Supersession gate (BindingVisibilityTest)

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/BindingVisibilityTest.kt | a WITNESSED incumbent is supersedable - we are looking at the file, so rank may settle the contest | `id_map_repository::tests::a_witnessed_incumbent_is_supersedable_we_are_looking_at_the_file_so_rank_may_settle_the_contest` | ported |
| domain/service/BindingVisibilityTest.kt | an UNSCANNED root's binding is NON-supersedable, however the two roots rank (D-C4-10) | `id_map_repository::tests::an_unscanned_roots_binding_is_non_supersedable_however_the_two_roots_rank_d_c4_10` | ported |
| domain/service/BindingVisibilityTest.kt | an unwitnessed MATERIALIZED incumbent is supersedable: its id lives in the file and may travel with it | `id_map_repository::tests::an_unwitnessed_materialized_incumbent_is_supersedable_its_id_lives_in_the_file_and_may_travel_with_it` | ported |
| domain/service/BindingVisibilityTest.kt | an unwitnessed UNMATERIALIZED incumbent is NEVER supersedable - the one loss nothing can undo | `id_map_repository::tests::an_unwitnessed_unmaterialized_incumbent_is_never_supersedable_the_one_loss_nothing_can_undo` | ported |
| domain/service/BindingVisibilityTest.kt | ...unless a PROOF covers it: an absence proof is authority, and it is the only other thing that is | `id_map_repository::tests::unless_a_proof_covers_it_an_absence_proof_is_authority_and_it_is_the_only_other_thing_that_is` | ported |
| domain/service/BindingVisibilityTest.kt | a DETACHED root's binding is sweepable - the operator already made the claim by removing the root (D2) | `id_map_repository::tests::a_detached_roots_binding_is_sweepable_the_operator_already_made_the_claim_by_removing_the_root_d2` | ported |
| domain/service/BindingVisibilityTest.kt | Supersession.NONE displaces nothing at all - an unstated authority is no authority | `id_map_repository::tests::supersession_none_displaces_nothing_at_all_an_unstated_authority_is_no_authority` | ported; `Supersession.NONE` is `Supersession::none()` |
| domain/service/BindingVisibilityTest.kt | witnessed page: a live owner | `binding_visibility::tests::witnessed_page_a_live_owner` | ported |
| domain/service/BindingVisibilityTest.kt | scanned root, MATERIALIZED page not found: the accepted move residue - not an owner, the id travels | `binding_visibility::tests::scanned_root_materialized_page_not_found_the_accepted_move_residue_not_an_owner_the_id_travels` | ported |
| domain/service/BindingVisibilityTest.kt | scanned root, UNMATERIALIZED page not found: an untouchable owner - that row is the ONLY record of its id | `binding_visibility::tests::scanned_root_unmaterialized_page_not_found_an_untouchable_owner_that_row_is_the_only_record_of_its_id` | ported |
| domain/service/BindingVisibilityTest.kt | unscanned-but-registered root: always an untouchable live owner | `binding_visibility::tests::unscanned_but_registered_root_always_an_untouchable_live_owner` | ported |
| domain/service/BindingVisibilityTest.kt | unregistered root: detached, not an owner at all (D2 - the boot WARN is its visibility) | `binding_visibility::tests::unregistered_root_detached_not_an_owner_at_all_d2_the_boot_warn_is_its_visibility` | ported |
| domain/service/BindingVisibilityTest.kt | an EMPTY registry detaches nothing: 'I do not know' is never a licence, on either side | `binding_visibility::tests::an_empty_registry_detaches_nothing_i_do_not_know_is_never_a_licence_on_either_side` | ported, both halves: `is_live` and the `may_displace` assertion on the same input |
| domain/service/BindingVisibilityTest.kt | an ineligible incumbent remains an identity owner but is not supersedable | `binding_visibility::tests::an_ineligible_incumbent_remains_an_identity_owner_but_is_not_supersedable` | ported, both halves: `is_live` and `may_displace`. `id_map_repository::tests::an_ineligible_witnessed_incumbent_is_not_supersedable` is a Rust-only control |
| domain/service/BindingVisibilityTest.kt | isOwner: a witnessed file carrying the SAME id is the page witnessing itself - still the owner | `binding_visibility::tests::is_owner_a_witnessed_file_carrying_the_same_id_is_the_page_witnessing_itself_still_the_owner` | ported |
| domain/service/BindingVisibilityTest.kt | isOwner: a witnessed file carrying a DIFFERENT id is re-identification - the incumbent still owns the old id | `binding_visibility::tests::is_owner_a_witnessed_file_carrying_a_different_id_is_re_identification_the_incumbent_still_owns_the_old_id` | ported |
| domain/service/BindingVisibilityTest.kt | isOwner: a witnessed file carrying NO id is reuse only when the binding was MATERIALIZED | `binding_visibility::tests::is_owner_a_witnessed_file_carrying_no_id_is_reuse_only_when_the_binding_was_materialized` | ported |
| domain/service/BindingVisibilityTest.kt | isOwner: an UNWITNESSED owner short-circuits to the D16 rule, unchanged by the gate | `binding_visibility::tests::is_owner_an_unwitnessed_owner_short_circuits_to_the_d16_rule_unchanged_by_the_gate` | ported |

### Adapter tests (the store crate's real-SQLite suite)

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | unchanged confirmation advances only the root binding epoch, once, with no per-page writes | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store); asserts one transaction and an epoch advance of one step per confirmed binding |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | invalid confirmation input returns false without opening a transaction | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a missing root observation returns false without touching its live bindings | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | set mismatches, an extra row, and a matching tombstone fail closed without changing state | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | real, negative, and exhausted epochs fail before every binding mismatch or matching tombstone | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | confirmation is root-scoped across live and retired claims in another root | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | malformed, negative, and overflowing binding epochs throw before any confirmation write | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store); the Kotlin throw becomes the store's `Err` or panic, its unit's call |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a failure in the guarded epoch update rolls the confirmation transaction back | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a post-update confirmation failure leaves file-backed bindings and epoch unchanged after reopen | deferred | Needs the rusqlite `IdMapRepository` adapter on a file database (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | bind/find round-trip, including the materialized flag and the live rooted path | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | the composite key is per root: the same relative path binds independently under two roots | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | roots() is empty on a fresh db and distinct over bindings | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | markMaterialized flips only the flag | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | rebinding a key to a new id replaces the binding (duplicate reassignment) | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | an id moving to a new path supersedes its stale row (a moved file keeps its id) | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | ...but a bind that states NO authority takes the id from NOBODY: it is refused, and nothing is written | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store); binds under `Supersession::none()` |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | per-root identity (C5): the same relative path under ANOTHER root leaves BOTH bindings live - no cross-root supersede | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | the WITHIN-root move supersede is atomic: a failed upsert rolls the stale-unbind back, never orphaning the id | deferred | Needs the rusqlite `IdMapRepository` adapter and statement fault injection (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | binary at rest: every stored id_map.id is exactly 16 bytes (direct SQL, below the adapter) | deferred | Needs the rusqlite `IdMapRepository` adapter and raw SQL access (plainbase-store) |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | retired-unbound whole and point reads agree across roots, reclaim, refusal, and defensive live state | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| domain/service/AbsenceAuthorityTest.kt | bind REFUSES a retired id for another page of the SAME root - the tombstone reservation is per-root (C5) | deferred | Needs the rusqlite `IdMapRepository` and `RetirementRepository` adapters (plainbase-store) and `AbsenceWorld` (plainbase-testkit); asserts `bind`'s per-root tombstone refusal (`Refused { retired: true }`, nothing written), a foreign root's `Bound`, and the same page's reclaim |
| frameworks/sqldelight/SqliteBusyBeginImmediateTest.kt | stock SQLDelight driver should report SQLITE_BUSY for the same race | deferred | The differential control for the native busy rows below: a deferred-begin transaction fails busy without waiting. The store needs its own control (a DEFERRED rusqlite transaction racing `bind`); the stock SQLDelight driver has no Rust counterpart |

Native tests whose subject is the IdMap adapter. The native tier is dropped; these scenarios move to the store crate.
`SearchRetirementQueriesNativeTest` is listed above as input-only for the retirement types; for this port it asserts the
`retired_unbound_ids` and `is_retired_unbound` contract.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | same binding preserves state while every bound bind advances the epoch in-image | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store); pins the epoch advance on every `Bound`, idempotent re-binds included |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | rootsHoldingId, retiredRootsHoldingId and retiredAt round-trip in-image | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | the claimant queries return BOTH rows for a dual-root id in-image | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| nativeTest frameworks/sqldelight/ClaimantStateAtomicityTest.kt | claimantState reads live and retired in ONE statement with no transaction in-image | deferred | Needs the rusqlite `IdMapRepository` adapter and a statement-counting connection (plainbase-store); pins `claimant_state` as one statement off the write lock |
| nativeTest frameworks/sqldelight/RetiredReclaimNativeTest.kt | same-path bind reclaims a retired id and removes its tombstone in-image | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| nativeTest frameworks/sqldelight/PerRootTombstoneTest.kt | two roots each hold their own tombstone for one id in-image | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store) |
| nativeTest frameworks/sqldelight/DualRootIdentitySurvivalTest.kt | a cross-root duplicate id survives displacement and reclaim in-image | deferred | Needs the rusqlite `IdMapRepository` adapter (plainbase-store); every bind uses `Supersession::none()` |
| nativeTest frameworks/sqldelight/SearchRetirementQueriesNativeTest.kt | whole and point reads agree across roots, reclaim, and tombstone cardinality in-image | deferred | Needs the rusqlite `IdMapRepository`, `RetirementRepository`, `PageCheckpointRepository` and `DirtyPageRepository` adapters (plainbase-store); also pins the query plans |
| nativeTest frameworks/sqldelight/SearchRetirementQueriesNativeTest.kt | same-root live and retired imported state fails closed for whole and point reads | deferred | Needs the rusqlite `IdMapRepository` and `RetirementRepository` adapters and raw SQL access (plainbase-store) |
| nativeTest frameworks/sqldelight/SqliteBusyBeginImmediateNativeTest.kt | a file-backed bind waits for a real writer in the native image | deferred | Needs the rusqlite `IdMapRepository` adapter on a file database (plainbase-store); `bind`'s own `BEGIN IMMEDIATE` waits out the busy budget |
| nativeTest frameworks/sqldelight/SqliteBusyBeginImmediateNativeTest.kt | a failed begin leaves the same native worker transaction clean | deferred | Needs the rusqlite store's transaction handling on a file database (plainbase-store); `bind` is the vehicle |

### Files that only use these types as inputs

Found by the same search. They test other units (an IdMap call or a fake `IdMapRepository` is setup or a fixture) and
are not rows here.

- domain/service (ported with `IndexBuilder`, `IndexIdentityAssignments`, `AdoptionPass`, `PageRootResolver`,
  `WritePipeline`, search and the absence pass): AbsenceAuthorityTest (the other tests), AbsenceInterleavingHarnessTest
  (the other tests), AbsenceWorld, AdoptionPassTest, ContentPolicyTestConstructors, DiscussionPageResolverTest,
  EpochMintRestoreRaceTest, GitAbsenceConvergenceTest, IndexBuilderCheckpointTest, IndexBuilderMultiRootTest,
  IndexBuilderReindexConcurrencyTest, IndexBuilderReindexTargetedTest, IndexBuilderRescanTest,
  IndexCollaboratorAuthorityTest (JVM reflection over `IndexBuilder` collaborators, including `bind$default`),
  IndexContentPolicyTest, IndexHarness, IndexIdentityAssignmentsTest, IndexPublicationStateTest,
  IndexSnapshotAssemblerTest, IndexSourceReaderIssueBufferingTest, MultiRootCorpusPerfTest,
  ObservationEpochConvergenceTest, OnlineMoveIdentityTest, PageRootResolverResolveTest, RequireDistinctIdsTest,
  RootDeleteAuthorityTest, SearchRetirementBacklogTest, SearchRetirementReclaimConcurrencyTest,
  SearchRetirementRecoveryTest, SearchRetirementTargetedTest, SearchRetirementWorld, UnreadPageIsNotAbsentTest,
  WritePathCorpusPerfTest, WritePipelineCreateRebuildRaceTest, WritePipelineCrossRootReindexTest,
  WritePipelineLockOrderingTest, WritePipelineTest.
- domain/root: InferredMintTripwireTest (an `IdBinding` list supplier as fixture).
- frameworks/sqldelight (plainbase-store, other adapters and migrations): AppDbMigrationTest, RetirementCrossRootIsolationTest,
  SqlDelightUrlAliasRepositoryTest.
- frameworks/objectstore: ObjectAbsenceWorld, ObjectBindingLatchTest, ObjectContentStoreOracleTest,
  ObjectListReadCompletenessTest, ObjectListRebindBetweenPollAndMintTest, ObjectMirrorReadAfterCompleteScanTest.
- frameworks/ktor and frameworks/mcp (plainbase-guard and plainbase-http): AbsenceUnverifiedWireTest, AdminRouteTest,
  AmbiguousIdMap, AssetUploadNoHistoryTest, AssetUploadRouteTest, BareArmFailClosedTest, HistoryCitationTest,
  HistoryRoutesTest, HistoryWriteCommitTest, MarkdownRouteTest, McpHarness, MultiRootRestHarness, MultiRootRuntimeTest,
  ObjectHybridRouteParityTest, PreviewRouteTest, ProposalContentPolicyTest, ReadGoldenTest, RestGoldenTest, RestHarness,
  RestRoutingTest, RootPinRestTest, SearchGoldenTest, WatchingRestHarness, WriteGoldenTest, WriteRestHarness,
  WriteRouteTest.
- frameworks/search, frameworks/discussion, frameworks/runtime, frameworks/cli and the root package (plainbase-cli and
  others): SearchEquivalenceTest, DiscussionHeapProbeTest, DiscussionPageSupplierCacheTest, DiscussionWireGoldenTest,
  IndexRuntimeFactoryTest, ForceRetireCommandTest, ForceRetireSearchRecoveryTest, LostDataDirRecoveryTest,
  ReindexCommandTest, RuntimeCompositionArchitectureTest, ServerRunTest.
- perf: WriteLockHoldProbeTest (its `applyProofs` rows are recorded above).
- frameworks/koin (not applicable, Koin is dropped): ContentModuleWiringTest, RepositoryModuleWiringTest,
  SearchModuleWiringTest.
- nativeTest (the native tier is dropped; scenarios move with their units): acceptance/Phase1AcceptanceNativeTest,
  domain/service/IndexBuilderNativeTest, WritePipelineNativeTest, frameworks/cli/ForceRetireCommandNativeTest,
  SearchRetirementLifecycleNativeTest, frameworks/ktor/NativeRestWiring,
  frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest, frameworks/search/SearchRetirementWiringNativeTest,
  frameworks/sqldelight/AppDbMigrationNativeTest.
