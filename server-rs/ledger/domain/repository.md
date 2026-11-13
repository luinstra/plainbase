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
`ledger/domain/service.md`. The DisableUserAtomicTest commit and rollback rows run on a real SQLite app database in
plainbase-guard.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/SetupServiceTest.kt | bootstrap creates a user + a builtin ADMIN grant and marks the token used | `service::setup_service::tests::bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used`; real-SQLite twin `plainbase-store` `auth_services::bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used_on_sqlite` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | a second consume of the same token fails: single-use | `service::setup_service::tests::a_second_consume_of_the_same_token_fails_single_use`; real-SQLite twin `plainbase-store` `auth_services::a_second_consume_of_the_same_token_fails_single_use_on_sqlite` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | a bootstrap consume with an already-taken username → UsernameExists (409), NOT a 500, and the token is not burned | `service::setup_service::tests::a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned`; real-SQLite twin `plainbase-store` `d2_rollback::a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned_on_sqlite` | ported over `FakeStore`, whose rollback is real (the body's copy is dropped); also asserts the commit decisions `[true, false, true]` |
| domain/service/SetupServiceTest.kt | consumeBootstrap REJECTS a RESET token: no cross-purpose privilege escalation to a new ADMIN | `service::setup_service::tests::consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin`; real-SQLite twin `plainbase-store` `auth_services::consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin_on_sqlite` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | consumeReset REJECTS a BOOTSTRAP token: purpose-bound symmetry can't regress | `service::setup_service::tests::consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress`; real-SQLite twin `plainbase-store` `auth_services::consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress_on_sqlite` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | the argon2 hash is NOT run for a bogus/cross-purpose token, but IS for a valid one (fix E) | `service::setup_service::tests::the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e`; real-SQLite twin `plainbase-store` `auth_services::the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e_on_sqlite` | ported over `FakeStore` |
| domain/service/SetupServiceTest.kt | a concurrent double-consume of one token admits exactly one (atomic markUsed + txn) | `service::setup_service::tests::a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn`; real-SQLite twin `plainbase-store` `auth_services::a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn_on_sqlite` | ported over `FakeStore`, two real threads |
| domain/service/LoginServiceTest.kt | correct credentials → Success with a minted session (re-read inside the txn still enabled) | `service::login_service::tests::correct_credentials_success_with_a_minted_session_re_read_inside_the_txn_still_enabled` | ported over `FakeStore` |
| domain/service/LoginServiceTest.kt | disabled between the verify and the txn re-read → Disabled, no session (B2a) | `service::login_service::tests::disabled_between_the_verify_and_the_txn_re_read_disabled_no_session_b2a` | ported; the held repository answers `find_by_username`, the `Injecting` scope's `users().find_by_id` answers the in-body re-read (D2 section 2) |
| domain/service/LoginServiceTest.kt | user vanished between the verify and the txn re-read → InvalidCredentials, no session (no existence leak) | `service::login_service::tests::user_vanished_between_the_verify_and_the_txn_re_read_invalid_credentials_no_session_no_existence_leak` | ported as the row above, the re-read answering `None` |
| domain/service/LoginServiceTest.kt | wrong password → InvalidCredentials, no session | `service::login_service::tests::wrong_password_invalid_credentials_no_session` | ported over `FakeStore` |
| domain/service/LoginServiceTest.kt | a disabled user → Disabled, and the dummy hash is still verified (timing parity) | `service::login_service::tests::a_disabled_user_disabled_and_the_dummy_hash_is_still_verified_timing_parity` | ported over `FakeStore` |
| domain/service/LoginServiceTest.kt | an unknown user → InvalidCredentials, and the dummy hash is verified exactly once (anti-enumeration) | `service::login_service::tests::an_unknown_user_invalid_credentials_and_the_dummy_hash_is_verified_exactly_once_anti_enumeration` | ported over `FakeStore` |
| domain/service/LoginRaceDisableTest.kt | a disable+revoke committed during the verify window leaves NO valid session for the user | `service::login_service::tests::a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user`; real-SQLite twin `plainbase-store` `d2_rollback::a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite` | ported over `FakeStore`; the adversary is the disable shape written inline (`set_disabled` and `revoke_all_for_user_in` in one transaction), so it needs no `GuardedAdminFacade` |
| domain/service/LoginRaceDisableTest.kt | a password change+revoke committed during the verify window leaves NO valid session for the user | `service::login_service::tests::a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user`; real-SQLite twin `plainbase-store` `d2_rollback::a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite` | ported over `FakeStore` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword revokes ALL of the user's sessions; a wrong current password leaves them intact | `service::setup_service::tests::change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact`; real-SQLite twin `plainbase-store` `auth_services::change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact_on_sqlite` | ported over `FakeStore` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | consumeReset revokes ALL of the user's sessions | `service::setup_service::tests::consume_reset_revokes_all_of_the_users_sessions`; real-SQLite twin `plainbase-store` `auth_services::consume_reset_revokes_all_of_the_users_sessions_on_sqlite` | ported over `FakeStore` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword rolls BOTH writes back when revoke fails: the old hash + the old sessions survive (B2b) | `service::setup_service::tests::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b`; real-SQLite twin `plainbase-store` `d2_rollback::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b_on_sqlite` | ported; fault injection decorates the scope, whose `sessions()` fails the revoke (D2 section 2) |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a user deleted between the verify and the txn body → UserNotFound, no rows mutated (B2b) | `service::setup_service::tests::a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b`; real-SQLite twin `plainbase-store` `auth_services::a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b_on_sqlite` | ported; the Kotlin call counter splits: the held repository answers the bare read, the `Injecting` scope's `users().find_by_id` returns `None` (D2 section 2) |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a concurrent password change committed before the txn body → WrongCurrentPassword, the newer hash survives (B2b drift) | `service::setup_service::tests::a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift`; real-SQLite twin `plainbase-store` `auth_services::a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift_on_sqlite` | ported; the racing reset stays on the held repository's bare first read |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | plainbase-guard `guarded_admin_facade::tests::success_disable_sets_the_flag_and_every_pre_existing_session_fails_authenticate_no_valid_session_survives` | Needs `GuardedAdminFacade` (plainbase-guard) and the store; ported there on a real SQLite app database (`ledger/guard/ktor.md`) |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | plainbase-guard `guarded_admin_facade::tests::rollback_a_failure_after_set_disabled_leaves_the_user_still_enabled_and_sessions_still_valid_all_or_nothing` | Needs `GuardedAdminFacade` and the store; ported there on a real SQLite app database (`ledger/guard/ktor.md`) |
| frameworks/ktor/DisableUserAtomicTest.kt | a non-existent userId returns false without opening a transaction | plainbase-guard `guarded_admin_facade::tests::a_non_existent_user_id_returns_false_without_opening_a_transaction` | Needs `GuardedAdminFacade`; ported in plainbase-guard (`ledger/guard/ktor.md`) |
| frameworks/ktor/GuardedAdminFacadeTest.kt | a username UNIQUE-constraint violation on insert maps to UsernameExists (not a 500), even past the preflight | deferred | Needs `GuardedAdminFacade`; ported in plainbase-guard (`ledger/guard/ktor.md`) |
| frameworks/ktor/GuardedAdminFacadeTest.kt | hashes the placeholder password OUTSIDE the create transaction, so the write lock is not held across argon2 | deferred | Needs `GuardedAdminFacade`; ported in plainbase-guard (`ledger/guard/ktor.md`) |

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
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | mark/all/get round-trip the root | plainbase-store `sqldelight/sql_delight_dirty_page_repository.rs` `mark_all_get_round_trip_the_root` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | get/clear are root-scoped: the same id under another root is a different journal key | plainbase-store `sqldelight/sql_delight_dirty_page_repository.rs` `get_clear_are_root_scoped_the_same_id_under_another_root_is_a_different_journal_key` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | isDirty is root-scoped: the same relative path under another root does not match | plainbase-store `sqldelight/sql_delight_dirty_page_repository.rs` `is_dirty_is_root_scoped_the_same_relative_path_under_another_root_does_not_match` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | malformed, future-version, and invalid-binding snapshots all fail closed and can never earn trust | plainbase-store `sqldelight/sql_delight_root_topology_repository.rs` `malformed_future_version_and_invalid_binding_snapshots_all_fail_closed_and_can_never_earn_trust` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | the ERROR level does not change what observeBinding RETURNS: Unreadable whether the level is off or on | plainbase-store `sqldelight/sql_delight_root_topology_repository.rs` `the_error_level_does_not_change_what_observe_binding_returns_unreadable_whether_the_level_is_off_or_on` | ported with the rusqlite adapter and a scoped tracing capture; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | a manifest from the previous binding cannot promote the currently configured binding | `crates/plainbase-domain/src/root/binding_latch.rs` `a_manifest_from_the_previous_binding_cannot_promote_the_currently_configured_binding` | ported with `BindingLatch`: the test runs `BindingLatch.proven` over its own in-memory `RecordingTopologyRepository`, not the SQLDelight adapter. See `ledger/domain/root.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | register/find round-trip and aliases() | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `register_find_round_trip_and_aliases` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | a cross-root target round-trips its OWN root, not the alias path's root (C2) | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `a_cross_root_target_round_trips_its_own_root_not_the_alias_paths_root_c2` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | chain-collapse on write: after two moves both old paths point at the page id, one hop each | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `chain_collapse_on_write_after_two_moves_both_old_paths_point_at_the_page_id_one_hop_each` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | re-registering a path re-points it (one row per rooted path) | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `re_registering_a_path_re_points_it_one_row_per_rooted_path` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | re-pointing an alias to a target in a DIFFERENT root carries the new target_root (FIX BLOCKING 1) | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `re_pointing_an_alias_to_a_target_in_a_different_root_carries_the_new_target_root_fix_blocking_1` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | the same alias path in two roots is two independent rows (per-root URL space, C2) | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `the_same_alias_path_in_two_roots_is_two_independent_rows_per_root_url_space_c2` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | canonical-shadow drop: the shadowed alias is removed and recorded as a redirect_conflict issue | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `canonical_shadow_drop_the_shadowed_alias_is_removed_and_recorded_as_a_redirect_conflict_issue` | ported with the rusqlite `UrlAliasRepository` and `IdMapRepository` adapters on one AppDb; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | dropShadowed only drops its own root's row (a cross-root canonical never sheds another root's alias) | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `drop_shadowed_only_drops_its_own_roots_row_a_cross_root_canonical_never_sheds_another_roots_alias` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | dropShadowed is null when no alias claims the canonical path | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `drop_shadowed_is_null_when_no_alias_claims_the_canonical_path` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | binary at rest: every stored url_alias.id is exactly 16 bytes (direct SQL, below the adapter) | plainbase-store `sqldelight/sql_delight_url_alias_repository.rs` `binary_at_rest_every_stored_url_alias_id_is_exactly_16_bytes_direct_sql_below_the_adapter` | ported with the rusqlite adapter and direct SQL through `AppDb::read`; see `ledger/store/sqldelight.md` |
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
| frameworks/sqldelight/RetirementCrossRootIsolationTest.kt | retiring (main, X) reaps only main's dirty_page + page_checkpoint rows; extra's same-id rows survive | `cross_adapter::retiring_main_x_reaps_only_mains_dirty_page_page_checkpoint_rows_extras_same_id_rows_survive` | Ported over one real file with the same id, paths, materialization, hashes, stages and checkpoint values. Both roots are seeded in a single replace; only the retired root loses recovery state. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | byte identity at one occurrence: every record renders exactly the text the in-transaction call wrote | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `byte_identity_at_one_occurrence_every_record_renders_exactly_the_text_the_in_transaction_call_wrote` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | dedupe suffix: proofs sharing one key render ONE line carrying the occurrence count | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `dedupe_suffix_proofs_sharing_one_key_render_one_line_carrying_the_occurrence_count` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | refusal summing: several partial refutations of one root and source render one SUMMED line | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `refusal_summing_several_partial_refutations_of_one_root_and_source_render_one_summed_line` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | cap overflow: the budget is JOINT across notes and refusals, and the overflow is announced | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `cap_overflow_the_budget_is_joint_across_notes_and_refusals_and_the_overflow_is_announced` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | null-token staleness is dropped at ACCUMULATION, so it never spends a budget slot | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `null_token_staleness_is_dropped_at_accumulation_so_it_never_spends_a_budget_slot` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | a rolled-back transaction emits nothing, and the same batch that commits emits its records | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `a_rolled_back_transaction_emits_nothing_and_the_same_batch_that_commits_emits_its_records` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | levels off at CONSTRUCTION accumulate nothing, even when the level is turned on inside the transaction | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `levels_off_at_construction_accumulate_nothing_even_when_the_level_is_turned_on_inside_the_transaction` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | emission order: notes, then refusal totals, then the overflow notice, then the pass summary | `crates/plainbase-store/src/sqldelight/sql_delight_retirement_repository.rs` `emission_order_notes_then_refusal_totals_then_the_overflow_notice_then_the_pass_summary` | ported in plainbase-store; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a real accepted proof retires the rooted binding, deletes recovery state, and leaves authority reads read-only | `cross_adapter::a_real_accepted_proof_retires_the_rooted_binding_deletes_recovery_state_and_leaves_authority_reads_read_only` | Ported with the same rooted bindings, ids, checkpoint paths and recovery hashes. The real accepted proof deletes only its binding and recovery state; metadata equality and one traced statement per authority read pin read-only behavior. |
| perf/WriteLockHoldProbeTest.kt | H2 surviving applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction. Every adapter it builds is ported (`WriteLockHoldProbeTest.kt:695-698`); what remains is the probe's own driver harness (`ProbeDriver` and the stock DEFERRED `JdbcSqliteDriver` arm, `:688-693`), which no plan job ports yet |
| perf/WriteLockHoldProbeTest.kt | H2-full covers-full applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction. Every adapter it builds is ported (`WriteLockHoldProbeTest.kt:695-698`); what remains is the probe's own driver harness (`ProbeDriver` and the stock DEFERRED `JdbcSqliteDriver` arm, `:688-693`), which no plan job ports yet |
| perf/WriteLockHoldProbeTest.kt | H3a stale applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction. Every adapter it builds is ported (`WriteLockHoldProbeTest.kt:695-698`); what remains is the probe's own driver harness (`ProbeDriver` and the stock DEFERRED `JdbcSqliteDriver` arm, `:688-693`), which no plan job ports yet |
| perf/WriteLockHoldProbeTest.kt | H3b stale applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction. Every adapter it builds is ported (`WriteLockHoldProbeTest.kt:695-698`); what remains is the probe's own driver harness (`ProbeDriver` and the stock DEFERRED `JdbcSqliteDriver` arm, `:688-693`), which no plan job ports yet |
| perf/WriteLockHoldProbeTest.kt | H4 witnessed applyProofs write-lock hold | deferred | Write-lock hold probe of the rusqlite `apply_proofs` transaction. Every adapter it builds is ported (`WriteLockHoldProbeTest.kt:695-698`); what remains is the probe's own driver harness (`ProbeDriver` and the stock DEFERRED `JdbcSqliteDriver` arm, `:688-693`), which no plan job ports yet |

Native tests whose subject is one of these ports. The native tier is dropped, but these scenarios assert the port
contract (a bind revokes a proof; nothing logs inside the transaction), so they move to the store crate:

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| nativeTest frameworks/sqldelight/BindRevokesProofNativeTest.kt | unchanged confirmation revokes an epoch proof without changing observation or recovery state | `cross_adapter::unchanged_confirmation_revokes_an_epoch_proof_without_changing_observation_or_recovery_state` | Ported on a real file with the same path, id and recovery row. The epoch proof is earned through ObservationEpoch on independent tokens because the Rust inferred mint is private. Confirmation leaves observation unchanged, advances epoch to 1 and preserves both live binding and recovery. |
| nativeTest frameworks/sqldelight/BindRevokesProofNativeTest.kt | a re-bind revokes a proof minted before it - the re-created binding and its dirty_page recovery row survive | `cross_adapter::a_re_bind_revokes_a_proof_minted_before_it_the_re_created_binding_and_its_dirty_page_recovery_row_survive` | Ported with the same id, path and recovery row, earning the EPOCH proof through the public ObservationEpoch API. The observation is also asserted unchanged, isolating binding freshness. |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a stale proof | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_stale_proof` | Ported with the same root, stamps and proof. A bounded one-shot tracing subscriber blocks WARN; a second file connection takes zero-timeout BEGIN IMMEDIATE and rolls back its probe. Full message is frozen in tests/fixtures/cross_adapter/logs.tsv. |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a revoke | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_revoke` | Ported with the same root and observation. The INFO consumer is held blocked while a second connection takes zero-timeout BEGIN IMMEDIATE. Full message is frozen in tests/fixtures/cross_adapter/logs.tsv. |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a binding change | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_binding_change` | Ported with the same root, bindings, two paths and ids. A bounded WARN consumer remains blocked while an independent zero-timeout writer succeeds. Full message, including the two-binding count, is pinned. |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a corrupt at-risk snapshot | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_corrupt_at_risk_snapshot` | Ported with the same root, binding, version-999 and invalid-UUID snapshots. The ERROR consumer blocks during the version refusal while a second writer succeeds; both complete messages are pinned. The invalid-binding phase pins text only. |

### Retirement contract tests through the absence world

These call `applyProofs` (or drive a pass into it) on a real SQLite store and assert its result: the freshness
compares, the cross-root and binding re-reads, the witness refutation, the standing gate, the advances early return
and the checkpoint compare. They need the store and the `AbsenceWorld` harness, which builds an `IndexBuilder`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/AbsenceAuthorityTest.kt | path reuse preserves the old permalink: a DIFFERENT page at the same path takes a fresh id, the tombstone stands | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` (plainbase-testkit, with `IndexBuilder`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | a revocation committed BEFORE the reap transaction yields ZERO deletes | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | a proof minted for root A cannot retire anything in root B - no cross-root replay | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | a live X in root B does NOT refute root A's retirement of X - the per-root witness (R11 wedge-fix) | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | SEEING the page refutes an INFERRED absence, and refutes a CAUSED one NOT AT ALL - the fault line is the source | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | a proof whose binding no longer carries that id retires NOTHING - the page at that path is someone else's now | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and an inferred-proof test mint |
| domain/service/AbsenceAuthorityTest.kt | an advances-only call (no proofs) still runs the transaction and lands the checkpoint - the widened early return | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` |
| domain/service/AbsenceAuthorityTest.kt | an advance whose token matches lands; one whose token was revoked does not - the same compare a proof rides | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` |
| domain/service/AbsenceAuthorityTest.kt | gitHead round-trips through upsert - a later advance overwrites the recorded head | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store) and `AbsenceWorld` |
| domain/service/GitAbsenceConvergenceTest.kt | force-retiring a hidden git deletion lets the retained checkpoint advance | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a revoke from OUTSIDE the pass drops the git proof AND its advance in the same transaction | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a root marked UNAVAILABLE after the scan drops the git proof AND withholds its advance - a lost root has no standing | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a mark landing between the CALL and the apply TRANSACTION still drops the proof - standing is read inside the boundary | deferred | Needs the rusqlite `RetirementRepository` (plainbase-store), `AbsenceWorld` and the absence pass (domain/service `IndexBuilder`); pins the in-transaction `unavailable_now` read. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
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
| frameworks/sqldelight/SqliteBusyBeginImmediateTest.kt | stock SQLDelight driver should report SQLITE_BUSY for the same race | not applicable | SQLDelight's stock JVM driver has no Rust counterpart and the public AppDb API deliberately offers no DEFERRED mode. Rust-only `cross_adapter::deferred_read_to_write_promotion_reports_busy_without_waiting_for_the_holder` uses the same file-backed SQLite race, ids, paths and 3000 ms budget to show DEFERRED read-to-write promotion returns DatabaseBusy within 200 ms while the holder remains locked. This control is not a Rust IdMap.bind execution. The Kotlin row's purpose, showing the positive harness can observe the deferred-promotion defect, holds on the Rust positive row: with `BEGIN DEFERRED` in place of `BEGIN IMMEDIATE` in `AppDb::write`, `cross_adapter::a_file_backed_bind_waits_for_a_real_writer_in_the_native_image` fails because the binder runs BEGIN DEFERRED, three reads and the DELETE, then rolls back, all inside the 200 ms held window (validator drill, 2026-11-13, edited back). |

Native tests whose subject is the IdMap adapter. The native tier is dropped; these scenarios move to the store crate.
`SearchRetirementQueriesNativeTest` is listed above as input-only for the retirement types; for this port it asserts the
`retired_unbound_ids` and `is_retired_unbound` contract.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | same binding preserves state while every bound bind advances the epoch in-image | plainbase-store `sql_delight_id_map_repository::tests::same_binding_preserves_state_while_every_bound_bind_advances_the_epoch_in_image` | Ported in the store crate; see `ledger/store/sqldelight.md` |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | rootsHoldingId, retiredRootsHoldingId and retiredAt round-trip in-image | plainbase-store `sql_delight_id_map_repository::tests::roots_holding_id_retired_roots_holding_id_and_retired_at_round_trip_in_image` | Ported in the store crate; see `ledger/store/sqldelight.md` |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | the claimant queries return BOTH rows for a dual-root id in-image | plainbase-store `sql_delight_id_map_repository::tests::the_claimant_queries_return_both_rows_for_a_dual_root_id_in_image` | Ported in the store crate; see `ledger/store/sqldelight.md` |
| nativeTest frameworks/sqldelight/ClaimantStateAtomicityTest.kt | claimantState reads live and retired in ONE statement with no transaction in-image | plainbase-store `sql_delight_id_map_repository::tests::claimant_state_reads_live_and_retired_in_one_statement_with_no_transaction_in_image` | Ported in the store crate: the one-statement count through a rusqlite `trace_v2` statement recorder on the repository's connections, and the no-transaction half by holding the write lock from a second AppDb. See `ledger/store/sqldelight.md` |
| nativeTest frameworks/sqldelight/RetiredReclaimNativeTest.kt | same-path bind reclaims a retired id and removes its tombstone in-image | plainbase-store `sql_delight_id_map_repository::tests::same_path_bind_reclaims_a_retired_id_and_removes_its_tombstone_in_image` | Ported in the store crate; see `ledger/store/sqldelight.md` |
| nativeTest frameworks/sqldelight/PerRootTombstoneTest.kt | two roots each hold their own tombstone for one id in-image | plainbase-store `sql_delight_id_map_repository::tests::two_roots_each_hold_their_own_tombstone_for_one_id_in_image` | Ported in the store crate; see `ledger/store/sqldelight.md` |
| nativeTest frameworks/sqldelight/DualRootIdentitySurvivalTest.kt | a cross-root duplicate id survives displacement and reclaim in-image | plainbase-store `sql_delight_id_map_repository::tests::a_cross_root_duplicate_id_survives_displacement_and_reclaim_in_image` | Ported in the store crate with every bind on `Supersession::none()`; see `ledger/store/sqldelight.md` |
| nativeTest frameworks/sqldelight/SearchRetirementQueriesNativeTest.kt | whole and point reads agree across roots, reclaim, and tombstone cardinality in-image | `cross_adapter::whole_and_point_reads_agree_across_roots_reclaim_and_tombstone_cardinality_in_image` | Ported with the same five ids, rooted paths, survivor checkpoint and dirty row. SQLite trace pins one actual statement and no transaction for each authority read; captured SQL is prepared to verify zero/two parameters and query plans. Metadata is unchanged; same-path reclaim physically removes exactly one tombstone. |
| nativeTest frameworks/sqldelight/SearchRetirementQueriesNativeTest.kt | same-root live and retired imported state fails closed for whole and point reads | `cross_adapter::same_root_live_and_retired_imported_state_fails_closed_for_whole_and_point_reads` | Ported with the same id and original/imported paths. Raw imported state retains a tombstone alongside a live claim; whole and point reads both exclude it in one autocommit statement and leave both claims unchanged. |
| nativeTest frameworks/sqldelight/SqliteBusyBeginImmediateNativeTest.kt | a file-backed bind waits for a real writer in the native image | `cross_adapter::a_file_backed_bind_waits_for_a_real_writer_in_the_native_image` | Ported with the same holder/contender paths and ids on independent file connections and the 3000 ms budget. Statement trace observes the binder at BEGIN IMMEDIATE, with no later statement during the 200 ms held window; release allows bind to return Bound and both bindings survive. |
| nativeTest frameworks/sqldelight/SqliteBusyBeginImmediateNativeTest.kt | a failed begin leaves the same native worker transaction clean | `begin_immediate_sqlite_driver::tests::a_failed_begin_leaves_the_same_native_worker_transaction_clean` | Already ported in plainbase-store: real file lock, 3000 ms failed BEGIN, same-worker retry and rollback probe with unchanged ids/paths. The SQLite busy error is matched by typed DatabaseBusy rather than xerial message text. |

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

## PageCheckpoint repository

Kotlin tests for `PageCheckpointRepository.kt` (the port and its `replaceFrom` extension, `replace_from` on
`dyn PageCheckpointRepository` in Rust). Same conventions as above.

Method, so the set can be recomputed: `rg -l 'PageCheckpointRepository|replaceFrom|page_checkpoint|heckpoints?\.load\(\)|replaceCalls|repo\.load\(\)'`
over `server/src/test` and `server/src/nativeTest` lists 44 files; in each, every Kotest `test("...")` and JUnit `@Test fun`
block whose body, or a helper it calls, reads the checkpoint was read and classified. Row rule: a block has a row when its
expected checkpoint value depends on what `replace_from` merges and retains after a publication, or on a `replace`/`load`
round trip. Left out: blocks where `load()` is only a before/after probe across an operation that publishes nothing (a
refused rebuild, a search-only rebuild, an admin reindex, an admission refusal), blocks whose checkpoint change is
`apply_proofs`' own row delete with no publication after it, and blocks that only seed a checkpoint or wire `replaceFrom`
as a listener. 37 blocks have a row; every other file and block is accounted for below.

Only `SqlDelightPageCheckpointRepositoryTest`'s R18 has the merge as its whole subject; it is ported over the in-memory
`MemoryCheckpoints` port in `page_checkpoint_repository::tests`, not SQLite; the same scenario against the rusqlite
adapter is plainbase-store's `sql_delight_page_checkpoint_repository::tests` R18 (`ledger/store/sqldelight.md`). The
rusqlite adapter is ported; the publication rows still need the real-adapter fixtures (T1/T3). `IndexBuilder` is ported
(domain/service).

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/SqlDelightPageCheckpointRepositoryTest.kt | R18: replaceFrom retains a DOWN root's (root, id) checkpoint when a LIVE root holds the SAME id | `page_checkpoint_repository::tests::r18_replace_from_retains_a_down_roots_root_id_checkpoint_when_a_live_root_holds_the_same_id` | ported over the in-memory port with the same ids, paths and expected map; seen red with the loaded rows dropped. The adapter half, which stores one id under two roots and so pins the store's `(root, id)` primary key, is plainbase-store `sqldelight/sql_delight_page_checkpoint_repository.rs` `r18_replace_from_retains_a_down_roots_root_id_checkpoint_when_a_live_root_holds_the_same_id`; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightPageCheckpointRepositoryTest.kt | replace/load round-trip the rooted key, including a null urlPath (collision loser) | plainbase-store `sqldelight/sql_delight_page_checkpoint_repository.rs` `replace_load_round_trip_the_rooted_key_including_a_null_url_path_collision_loser` | ported with the rusqlite adapter; see `ledger/store/sqldelight.md` |
| frameworks/sqldelight/SqlDelightPageCheckpointRepositoryTest.kt | a corrupt root name degrades load() to the empty checkpoint (§B3 advisory, never a startup failure) | plainbase-store `sqldelight/sql_delight_page_checkpoint_repository.rs` `a_corrupt_root_name_degrades_load_to_the_empty_checkpoint_b3_advisory_never_a_startup_failure` | ported with the rusqlite adapter and the same raw UPDATE. The total `load` (one undecodable row beside a valid one empties the whole load) is the store's Rust-only `one_undecodable_column_beside_a_valid_row_empties_the_whole_load`; see `ledger/store/sqldelight.md` |
| domain/service/IndexBuilderCheckpointTest.kt | a MATERIALIZED page moved while the server was down records its alias from the checkpoint; the old URL 301s | deferred | asserts `load()` after the first publish (:81). Needs `IndexBuilder` and the restartable harness; the rusqlite adapter is ported (plainbase-store). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1), and a Ktor test application (T3). |
| domain/service/IndexBuilderCheckpointTest.kt | advisory: garbage checkpoint rows load as the empty checkpoint: rebuild succeeds, no alias, no error | deferred | asserts `load()` is empty over a 3-byte id BLOB (:143), the adapter's degrade. The rusqlite adapter is ported; that degrade, beside a valid row, is the `x'BADBAD'` case of plainbase-store `one_undecodable_column_beside_a_valid_row_empties_the_whole_load`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderCheckpointTest.kt | the checkpoint listener upserts on every publish, with collision losers checkpointed as null | deferred | asserts `load()` after two publishes (:165, :174). Needs `IndexBuilder`. The `replace_from` half, over the snapshots those publishes hand the listener, is `page_checkpoint_repository::tests::a_publish_upserts_what_it_saw_with_a_collision_loser_as_none_and_a_second_publish_keeps_the_unseen_row`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderReindexTargetedTest.kt | reindex's render, search, AND checkpoint work are independent of corpus size | deferred | asserts zero `replace` calls on a targeted reindex (:123), the builder's rule that only a full publication writes the checkpoint. Needs `IndexBuilder`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderReindexTargetedTest.kt | a full rebuild DOES write the checkpoint once: proving the reindex asymmetry | deferred | asserts one `replace` per full publication (:134). Needs `IndexBuilder`. The `replace_from` half is `page_checkpoint_repository::tests::replace_from_writes_the_checkpoint_with_exactly_one_replace`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexPublicationStateTest.kt | should publish updated content without an obsolete plural observation read | deferred | asserts the exact checkpoint before and after a publish (:70, :96). Needs `IndexBuilder`'s publication graph; the rusqlite adapter is ported (plainbase-store). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexPublicationStateTest.kt | should propagate required singular observation failure and recover on retry | deferred | asserts the checkpoint is unchanged by the failed rebuild (:113, :125) and exact after the retry publishes (:148). Needs `IndexBuilder`; the rusqlite adapter is ported (plainbase-store). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard buffered issues on a live history failure and record them once on retry | deferred | asserts exact checkpoint maps after publishes, directly (:73) and as seen by a later listener (:100, :134). Needs `IndexBuilder` (U8) and its buffering graph's real adapters, `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories (T1); `IndexSourceReader` itself is ported (U3). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/AbsenceAuthorityTest.kt | the handbook decoy: a 3-page scan of a DIFFERENT tree reaps NOTHING from the 497 rows it cannot see | deferred | asserts every corpus id keeps its checkpoint row after the decoy publish (:77), the retain rule. Needs `AbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | partial restore: 40 pages of 1000 come back, and the other 960 rows survive it | deferred | asserts 1001 checkpoint rows after the partial publish (:106). Needs `AbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | inode reuse + a ZERO-page scan reaps nothing - and 'this process saw the corpus once' is not evidence | deferred | asserts the rollback id keeps its row (:162). Needs `AbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/ObservationEpochConvergenceTest.kt | an ONLINE DELETE inside an unbroken epoch REAPS - the binding retires, the checkpoint and the search row go with it | deferred | asserts the retired (extra, id) row is gone after the reaping publish (:60). Needs `AbsenceWorld`, `IndexBuilder` and the store; also a row in `root.md`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/ObservationEpochConvergenceTest.kt | RESTART into a decoy tree: the OPENING scan mints NO proofs, and looking twice does not promote it | deferred | asserts every corpus id keeps its row (:100). Needs `AbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/RootDeleteAuthorityTest.kt | a scan that vanishes MID-WALK and returns SHORT gets NO delete authority: the section carries, the checkpoints stay | deferred | asserts the rollback id keeps its row (:74, :84). Needs `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| domain/service/RootDeleteAuthorityTest.kt | a root that scans to ZERO pages with durable rows, whose corpus we never saw, is a BROKEN VIEW: nothing is deleted | deferred | asserts the rollback id keeps its row (:140, :157). Needs `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| domain/service/RootDeleteAuthorityTest.kt | a watched drain without an accepted proof does NOT reap - it remains in LIMBO | deferred | asserts the rollback id keeps its row (:199). Needs `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| frameworks/ktor/MultiRootRuntimeTest.kt | an extra root vanishing mid-run is marked, its section is CARRIED, and no durable row is deleted for it | deferred | asserts the row count is unchanged across the carrying publish (:144). Needs the multi-root REST harness (plainbase-http), `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/MultiRootRuntimeTest.kt | an UNMOUNTED root looks empty and is NOT: it is marked, carried, and nothing is deleted for it | deferred | asserts the row count is unchanged across the publish (:454). Needs the multi-root REST harness, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/MultiRootRuntimeTest.kt | the FIRST publish under a boot-unavailable root preserves checkpoints and the live binding | deferred | asserts the down root's seeded row survives the first publish (:511). Needs the multi-root REST harness, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/MultiRootRuntimeTest.kt | the first publish after a root is DETACHED does not delete its page_checkpoint rows | deferred | asserts the row count and the detached root's row after the publish (:637, :638). Needs the multi-root REST harness, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should retain every bound page when one enumerated candidate loses bytes after a complete scan | deferred | asserts the exact checkpoint after the initial publish (`prepareInitial`, :450) and after the poll (:116). Needs `ObjectAbsenceWorld` (plainbase-objectstore), `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should publish bytes without identity as an unmaterialized page | deferred | asserts the exact checkpoint (:450, :164). Needs `ObjectAbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should retire prior bindings when a complete generation has zero Markdown candidates | deferred | asserts the checkpoint is empty after the retiring publish (:450, :194). Needs `ObjectAbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should retire prior pages while excluding assets and ignored or metadata descendants | deferred | asserts the checkpoint is empty after the retiring publish (:450, :242). Needs `ObjectAbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should retain bindings when the walk is incomplete even though every read succeeds | deferred | asserts the checkpoint is unchanged after an incomplete walk's publish (:450, :287). Needs `ObjectAbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should isolate object-list retirement between programmatic object roots | deferred | asserts the exact checkpoint after the retirement in one root (:371). Needs its own `DualObjectWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `DualObjectWorld` over real adapters (`LocalContentStore`, `ObjectContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| frameworks/objectstore/ObjectMirrorReadAfterCompleteScanTest.kt | should retain the materialized binding when the mirror loses the renamed page after a complete scan | deferred | asserts checkpoint rows after the initial publish (`prepareInitial`, :301) and the poll (:100, :105, :138, `requirePostPollState` :338). Needs `ObjectAbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/objectstore/ObjectMirrorReadAfterCompleteScanTest.kt | should preserve the renamed page when its mirror bytes remain readable | deferred | asserts the checkpoint keys and values (:189, :190, :192). Needs `ObjectAbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/objectstore/ObjectMirrorReadAfterCompleteScanTest.kt | should retire the old binding when the bucket genuinely deletes the page | deferred | asserts only the anchor's row remains (:240). Needs `ObjectAbsenceWorld`, `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on ObjectAbsenceWorld (T1). |
| frameworks/runtime/IndexRuntimeFactoryTest.kt | observed and offline profiles forward real sources and keep authority boundaries distinct | deferred | asserts the offline publish leaves exactly the snapshot's (rooted, urlPath) pairs (:353), and two `load` calls with one `replace` across that rebuild (:344, :345): the builder's startup load plus `replace_from`'s one `load` and one `replace`. Needs the runtime factory (plainbase-cli), `IndexBuilder` and the store. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`), which the testkit provides (T1). |
| frameworks/koin/CheckpointModuleWiringTest.kt | the serve module graph collects both publication listeners; a rebuild persists the checkpoint | not applicable | Koin is dropped. The plainbase-cli composition root must register `replace_from` as a publication listener, and its own wiring test replaces this one |
| nativeTest frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest.kt | renamed page disappearing after a complete scan retains the materialized binding | deferred | The native tier is dropped; the scenario is the JVM row above. Asserts checkpoint rows (:131, `prepare` :280) |
| nativeTest frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest.kt | readable rename preserves the materialized page without retirement | deferred | The native tier is dropped; the scenario is the JVM row above. Asserts checkpoint values (:189, :192) |
| nativeTest frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest.kt | genuine deletion retires the old binding while the anchor remains | deferred | The native tier is dropped; the scenario is the JVM row above. Asserts the exact checkpoint (:222) |

Already recorded elsewhere, not repeated here: `RetirementCrossRootIsolationTest` "retiring (main, X) reaps only main's
dirty_page + page_checkpoint rows; extra's same-id rows survive" and `SqlDelightIdMapRepositoryTest` "a real accepted
proof retires the rooted binding, deletes recovery state, and leaves authority reads read-only" (both `apply_proofs`' row
delete, earlier in this file); `AbsenceInterleavingHarnessTest` "C5.1 confirmation advances freshness before stale proof
apply, with a positive reap control" and its `runPass` matrix rows (earlier in this file); `SearchRetirementQueriesNativeTest`
"whole and point reads agree across roots, reclaim, and tombstone cardinality in-image" (earlier in this file);
`IndexBuilderMultiRootTest` "the rooted checkpoint closes a down-time SAME-root move: the first rebuild aliases from the
persisted (root, url)" (asserts the alias registry; `ledger/domain/service.md`).

Left out, by the row rule:
- Before/after probes across an operation that publishes nothing: `IndexIdentityAssignmentsTest` "later bind refusal
  leaves earlier durable effects and the old publication holder" and "eligible CREATE confirmation refusal preserves
  ordered fallback and old publication" (their one successful retry at :205 compares a later listener's view with the
  stored checkpoint, a listener-ordering property of `IndexBuilder`); `IndexSourceReaderIssueBufferingTest` "should
  discard every source buffer when a later source aborts unexpectedly"; `SearchRetirementRecoveryTest` "retirement failure
  and carried section recover through explicit rebuild after search outage", "partial retired deletion commits one page,
  rolls back the late page, and retries durably", "restored old search rows survive failed delivery, then explicit
  search-only cleanup" and "a detached explicit root removes its retired victim while carrying its unretired rows" (search
  recovery; the checkpoint is part of the application-metadata snapshot that must not move); `AdminRouteTest` "reindex
  reports accepted pages and removes a proven victim without changing the holder"; `ManagedAdmissionTest` "managed refusal
  precedes collaborators body entry and all index or filesystem effects"; `SearchModuleWiringTest` "production
  search-only rebuild uses shared durable retirement authority and leaves checkpoints unchanged" (Koin, dropped);
  `nativeTest SearchRetirementWiringNativeTest` "sequential retirement exclusion refusal reclaim and targeted upsert use
  real callbacks in-image".
- The checkpoint change is `apply_proofs`' row delete under a failed render, with no publication: `SearchRetirementRecoveryTest`
  "retirement followed by failed render is recovered by immediate explicit rebuild" (:186; its :199 is a search-only probe).
- `IndexBuilder`-subject tests that seed or empty the checkpoint and assert the URL or alias: `IndexBuilderCheckpointTest`
  "companion (§5.2 trade-off pinned): an UNMATERIALIZED page moved while down gets a fresh id and no alias" and "advisory:
  a checkpoint deleted before startup degrades to exactly the pre-Phase-2 behavior" (rows in `page.md` and `service.md`).
- Migrations, which read `page_checkpoint` through raw SQL (plainbase-store): `AppDbMigrationTest`, `nativeTest
  AppDbMigrationNativeTest`. Perf seeding and its shape check: `WriteLockHoldProbeTest` (`checkH1Shape` :1235).
- Harnesses, worlds and listener wiring with no checkpoint assertion: `IndexHarness`, `AbsenceWorld`, `SearchRetirementWorld`,
  `ObjectAbsenceWorld`, `MultiRootRestHarness` (`detachedRoot` seeds a row), `RequireDistinctIdsTest`,
  `LostDataDirRecoveryTest`, `ObjectMirrorLossTest` (KDoc only), `nativeTest NativeRestWiring`, `WritePipelineNativeTest`,
  `IndexBuilderNativeTest`, `Phase1AcceptanceNativeTest`; source-tree checks `IndexCollaboratorAuthorityTest`,
  `RuntimeCompositionArchitectureTest`, `ServerRunTest`; Koin wiring `RepositoryModuleWiringTest` (not applicable).

Rust-only tests in `page_checkpoint_repository::tests`, no Kotlin counterpart:
- `only_a_retired_row_is_dropped_and_the_snapshot_wins_in_place_while_new_rows_append_in_page_order`: the retired filter,
  a retired key held only by another root, the snapshot value replacing a retained row at its position, and new rows
  appended in page order (the order `replace` inserts). Seen red with the retired filter removed, and with the snapshot
  rows moved to the end (`shift_remove` then `insert`).
- `a_failed_replace_reaches_the_caller_as_the_store_error`.

Differential (not a test in the tree): `replace_from` over the in-memory port against the compiled Kotlin `replaceFrom`
over a recording `java.lang.reflect.Proxy` port, 5000 generated cases (prior rows in random order with null url paths,
1-3 roots, ids shared across roots, retired sets mixing prior, snapshot and unknown keys), comparing the replaced rows in
order and the `replace` count: 0 mismatches.
