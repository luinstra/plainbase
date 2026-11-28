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
| frameworks/ktor/AdminUserCrudTest.kt | an Admin creates a user (with a role + a one-time reset token), lists, disables, and resets | plainbase-testkit `admin_user_crud::an_admin_creates_a_user_with_a_role_a_one_time_reset_token_lists_disables_and_resets` | Enforced builtin login and cookie CSRF. Creating `newbie` with role `editor` returns 201 and a nonempty reset token. The 200 list omits password and hash, disable returns 204 with an empty segment between the ID and action, and reset returns 200. |
| frameworks/ktor/AdminUserCrudTest.kt | a non-Admin (editor) → 403 on admin user CRUD | plainbase-testkit `admin_user_crud::a_non_admin_editor_403_on_admin_user_crud` | The logged-in editor `ed` submits the valid cookie CSRF proof and gets 403 when creating `x` under enforced policy. |
| frameworks/ktor/AdminUserCrudTest.kt | creating a user with a taken username → 409 username_exists | plainbase-testkit `admin_user_crud::creating_a_user_with_a_taken_username_409_username_exists` | Creating the preseeded `taken` username returns 409 through the facade's duplicate outcome. The test checks the HTTP status, matching Kotlin's assertion. |
| frameworks/ktor/AdminUserCrudTest.kt | an unknown role is rejected without creating the user | plainbase-testkit `admin_user_crud::an_unknown_role_is_rejected_without_creating_the_user` | A request for `superuser` returns 400 `invalid_auth_request` and the subsequent list omits `newbie`. |
| frameworks/ktor/AdminUserCrudTest.kt | disabling or resetting a nonexistent user returns 404 | plainbase-testkit `admin_user_crud::disabling_or_resetting_a_nonexistent_user_returns_404` | Both operations return 404 for Kotlin's absent UUID through the guarded admin facade. |
| frameworks/ktor/AdminTokenRoutesTest.kt | mint → list (no secret in the list) → revoke | plainbase-testkit `admin_token_routes::mint_list_no_secret_in_the_list_revoke` | Minting `ci` in commit mode returns 201 and a `pb_` plaintext. The 200 list contains the ID and omits both the plaintext and `secret`. Revoke returns 204. |
| frameworks/ktor/AdminTokenRoutesTest.kt | a non-admin (viewer) → 403 on mint | plainbase-testkit `admin_token_routes::a_non_admin_viewer_403_on_mint` | Under enforced policy the seeded viewer's mint returns 403 through the guarded admin facade. |
| frameworks/ktor/AdminTokenRoutesTest.kt | mint rejects a blank label and unknown mode | plainbase-testkit `admin_token_routes::mint_rejects_a_blank_label_and_unknown_mode` | A single-space label and mode `root` both return 400 `invalid_auth_request`. The list is empty. Changing only the blank-label code to `invalid_request_body` failed the code assertion. |
| frameworks/ktor/AdminTokenRoutesTest.kt | role grant rejects blank subject fields and an unknown role | plainbase-testkit `admin_token_routes::role_grant_rejects_blank_subject_fields_and_an_unknown_role` | Blank issuer, blank external ID and role `owner` each return 400 `invalid_auth_request`. The lists contain `admin-id` and omit `carol`. |
| frameworks/ktor/AdminTokenRoutesTest.kt | the audit read returns recent decision rows | plainbase-testkit `admin_token_routes::the_audit_read_returns_recent_decision_rows` | After the read-only mint, the audit request with `limit=10` returns 200 and a nonempty entries array. |
| frameworks/ktor/AdminTokenRoutesTest.kt | role list + grant | plainbase-testkit `admin_token_routes::role_list_grant` | Granting `proxy/carol` editor returns 204 and the 200 role list contains `carol`. |
| frameworks/ktor/AdminTokenRoutesTest.kt | the token surface is reachable under a PROXY harness too (mode-independent) | plainbase-testkit `admin_token_routes::the_token_surface_is_reachable_under_a_proxy_harness_too_mode_independent` | An enforced proxy-mode harness with secret `s` and Kotlin's fixed builtin admin principal returns 200 on the token list. |

The Rust token-list regression also checks that an authorized `GET /api/v1/admin//%74okens` returns 200
and a trailing slash still returns 404. The wrong-method rescan regression checks that its 404 names the
original path, including the empty segment and percent escape.

Not rows: `domain/service/LoginRaceDisableTest.kt` writes the disable shape inline and its subject is the login (ported in
the domain ledger); `domain/service/IndexCollaboratorAuthorityTest.kt` only lists `AdminFacade.kt` in a source inventory;
`frameworks/ktor/RestHarness.kt` and `nativeTest/frameworks/ktor/NativeRestWiring.kt` are harnesses that construct the
facade. These use an `/api/v1/admin/*` route only as a gated or mutating target for another subject:
`frameworks/ktor/ProxyRoleDenyByDefaultTest.kt` and `ProxyAuthRouteTest.kt` (see [testkit/ktor.md](../testkit/ktor.md)),
`nativeTest/frameworks/ktor/ProxyAuthNativeTest.kt` (native proxy identity and secret extraction),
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

The cache tests supply snapshots directly. `guard_smoke::tree_json_is_memoized_per_snapshot_and_invalidated_by_a_rescan_c4`
covers `TreeJsonCache::new` with a real builder and guarded rescan of `demo-docs` with the unmaterialized deploy-guide seed. It ports the memo reuse, new
identity and equal bytes from `RestRoutingTest.kt:163`, and checks the guarded tree's returned bytes.
The u-browser coordinator owns allocation of the remaining HTTP 200 assertion through the REST harness.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/MultiRootRuntimeTest.kt | the tree's `primary` flag is the REGISTRY's primary, never the list's first entry | `multi_root_runtime::the_trees_primary_flag_is_the_registrys_primary_never_the_lists_first_entry` | Declares `extra` first and checks the tree's root order `extra, docs` and its primary flags `false, true` through the composed route. |
| frameworks/ktor/RootPolicyAuthzMatrixTest.kt | ... and it is ON THE WIRE, per root: without it the SPA offers Edit/New on a root whose every write 403s | `conformance::root_policy_authz_matrix::and_it_is_on_the_wire_per_root_without_it_the_spa_offers_edit_new_on_a_root_whose_every_write_403s` | With auth off, the tree's editable values are true for docs and open and false for locked, so the SPA can decide whether to offer Edit/New. |
| RootWiringArchitectureTest.kt | every `registry.isPrimary(...)` call site is ledgered: the projection may ask, a per-root fold may not | plainbase-testkit `root_wiring_architecture::every_registry_is_primary_call_site_is_ledgered_the_projection_may_ask_a_per_root_fold_may_not` | Ported as a scan of the Rust production sources: every `is_primary(` call minus the definition, comment-stripped, by file name. tree_json_cache.rs keeps its one call (the projection's `primary` flag) and root_registry.rs one (the model's `extras` partition). Also a row in `ledger/testkit/architecture.md`. |

Wire cases and their cache coverage

- `RestRoutingTest.kt:163` (`domain/root.md:66`, `domain/service.md:1048`, `testkit/ktor.md:9`). `guard_smoke::tree_json_is_memoized_per_snapshot_and_invalidated_by_a_rescan_c4` covers reuse and equal bytes with a new identity after a guarded rescan. The HTTP 200 on the same fixture still needs a dispatch.
- `MultiRootRuntimeTest.kt:77` (`protocol/protocol.md:286`). Closed by `multi_root_runtime::both_roots_serve_pages_tree_entries_in_d7_order_and_cross_root_search_hits`. The cache's empty-root counterpart is `the_initial_index_lists_empty_roots_in_registry_rank`.
- `MultiRootRuntimeTest.kt:108` (`domain/service.md:1050`). Closed by `multi_root_runtime::tree_display_names_are_optional_labels_and_never_replace_root_url_segments`. The cache's `Archive` label and `/archive` URL are checked by `an_availability_only_publication_invalidates_the_carried_tree`.
- `MultiRootRuntimeTest.kt:228` (`domain/service.md:1051`). Closed by `multi_root_runtime::the_tree_flips_its_entry_to_available_false_with_an_empty_subtree_never_the_stale_carried_listing`. The cache's counterpart is `an_availability_only_publication_invalidates_the_carried_tree`.
- `RestGoldenTest.kt:127` (`domain/service.md:1045`). `conformance::rest_golden::get_api_v1_tree_matches_the_shape_scoped_golden_m4_types_membership_field_values_incl_url` checks the populated wire tree. `the_initial_index_lists_empty_roots_in_registry_rank` checks flags and URLs for empty startup folders.
- `RestApiNativeTest.kt:39` (`domain/service.md:1052`). `conformance::rest_api_native::rest_surface_serves_page_json_tree_error_envelope_and_permalink_natively` checks the populated `guides` child and its URL. `the_initial_index_lists_empty_roots_in_registry_rank` checks the empty `docs` entry and the `folder` tag.

## GuardedReadFacade page reads

The census and witness decisions assign no Kotlin test declarations or assertion gaps to this slice.
The Rust-only tests in `guarded_read_facade.rs` check denial before registry, index and durable lookups, and no audit row for denied reads.
They check one snapshot load on a successful call to each method, no durable lookup on pinned page and permalink hits, root outages, unverified absence,
cross-root aliases, ranked claims and tombstones, browse fallbacks, and link filtering by root and path in document order. Selecting the first root for an ambiguous
bare ID makes `ambiguous_bare_page_id_does_not_select_the_first_root` return that root's payload
where the test expects `ServiceError::AmbiguousPageId`.

`RouteSupport.kt:372-456` catches denials, unavailable roots, unverified absence and ID ambiguity by
type. The facade returns `Ambiguous` as an outcome, which the route answers with 300. `PermalinkRoute.kt:135-137` also preserves
the 300 mapping if the collision-loser Markdown follow-up raises ambiguity. The root-content alias
redirect hides `AccessDenied` inside the facade. `RootContentRoute.kt:66-70` catches the route root's
`RootUnavailable` and serves the public shell. Other errors reach `KtorServer.kt:605-614`, which logs
the failure and sends `internal_error`. `PlainbaseMcpServer.kt:346-356` maps the same typed outcomes
for tools and logs other failures before answering `internal`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/ReadAuthzRouteTest.kt | enforced Markdown reads deny anonymous present and absent pages before validators on every document surface | `read_authz_route::enforced_markdown_reads_deny_anonymous_present_and_absent_pages_before_validators_on_every_document_surface` | With the embedded frontend fixture, all six conditional Markdown requests get 401 `unauthorized` across the ID, by-path and canonical surfaces. |
| frameworks/ktor/ReadAuthzRouteTest.kt | an enforced READ_ONLY agent receives the same Markdown source through ID, by-path, and canonical URLs | `read_authz_route::an_enforced_read_only_agent_receives_the_same_markdown_source_through_id_by_path_and_canonical_urls` | The minted read-only agent gets 200 and `text/markdown` from all three addresses. Each decoded body equals the source text. |
| frameworks/ktor/ReadAuthzRouteTest.kt | enforced permalink auth defers registered and unregistered root lookup until after checkRead | `read_authz_route::enforced_permalink_auth_defers_registered_and_unregistered_root_lookup_until_after_check_read` | Anonymous requests get 401 for rooted `docs`, unregistered `ghost` and the bare permalink to the same page. |
| frameworks/ktor/ReadAuthzRouteTest.kt | enforced: an unauthorized $suffix read DENIES present and absent ALIKE (no existence leak) | `read_authz_route::enforced_an_unauthorized_suffix_read_denies_present_and_absent_alike_no_existence_leak` | Both `validate-links` and `metadata` give the same 401 for the indexed and absent IDs, with an explicit 404 exclusion. |
| frameworks/ktor/ReadAuthzRouteTest.kt | enforced: a READ_ONLY agent is ALLOWED the $suffix read (200) | `read_authz_route::enforced_a_read_only_agent_is_allowed_the_suffix_read_200` | The minted read-only agent discovers the indexed ID by path and gets 200 from both suffixes. |
| frameworks/ktor/ReadAuthzRouteTest.kt | enforced: an ALLOWED $suffix read of a shape-valid UNKNOWN id is 404 page_not_found | `read_authz_route::enforced_an_allowed_suffix_read_of_a_shape_valid_unknown_id_is_404_page_not_found` | Both suffixes return 404 `page_not_found` to a read-only agent for the unindexed canonical UUID. |
| frameworks/ktor/ReadAuthzRouteTest.kt | read_file: GET /{id} markdown is the verbatim file &mdash; frontmatter fence AND raw body markup | `read_authz_route::read_file_get_id_markdown_is_the_verbatim_file_frontmatter_fence_and_raw_body_markup` | A read-only agent gets a JSON `markdown` string starting with the fence and containing `title: Doc`, the raw link target and the Kotlin code fence. |
| frameworks/ktor/RootedPermalinkMatrixTest.kt | the permalink READ matrix: present/retired/detached/absent/malformed on rooted and bare /p | `rooted_permalink_matrix::the_permalink_read_matrix_present_retired_detached_absent_malformed_on_rooted_and_bare_p` | Both present spellings redirect with either Accept form. Following the Markdown requests returns 200 with the heading. Registered tombstones return 410, the detached tombstone and unknowns return 404, malformed routes retain their 400 codes, and canonical uppercase still redirects. |
| frameworks/ktor/RootedPermalinkMatrixTest.kt | the DOWN-root rooted column: live-bound -> 503 root_unavailable; tombstone-only -> 410; absent -> 404; limbo under UP main -> 503 | `rooted_permalink_matrix::the_down_root_rooted_column_live_bound_503_root_unavailable_tombstone_only_410_absent_404_limbo_under_up_main_503` | A binding from before boot gets 503 `root_unavailable` under the missing root. Its post-boot tombstone returns 410 and an unknown ID returns 404. A binding without a snapshot page under main gets 503 `absence_unverified`. |
| frameworks/ktor/MultiRootRuntimeTest.kt | a read of a vanished root answers 503 root_unavailable with Retry-After - NEVER a 404 | `multi_root_runtime::a_read_of_a_vanished_root_answers_503_root_unavailable_with_retry_after_never_a_404` | Deletes the extra tree and rebuilds, then reads its page by the bare ID. Checks 503, `root_unavailable`, `Retry-After: 300`, and the message telling the agent to keep the page reference. |
| frameworks/ktor/MultiRootRuntimeTest.kt | a DANGLING alias (target id unbound) whose stored root is DOWN: by-path 404 and /docs serves the shell - never a 503/redirect | `multi_root_runtime::a_dangling_alias_target_id_unbound_whose_stored_root_is_down_by_path_404_and_docs_serves_the_shell_never_a_503_redirect` | Registers an alias from `docs/old/dead` to an unbound ID under boot-unavailable `extra`. The composed by-path route answers 404 and `/docs/old/dead` serves the embedded shell with 200. |
| frameworks/ktor/MultiRootRuntimeTest.kt | a DETACHED root (rows in the DB, name gone from roots{}) serves 404 on its permalink and boots cleanly | `multi_root_runtime::a_detached_root_rows_in_the_db_name_gone_from_roots_serves_404_on_its_permalink_and_boots_cleanly` | Seeds the durable binding and checkpoint for `archive` outside the configured roots. Its bare permalink answers 404 and health lists exactly `docs`, then `extra`. |
| frameworks/ktor/AbsenceUnverifiedWireTest.kt | an id the index does NOT bind is still an honest 404 - the classifier narrows the 404, it does not abolish it | `absence_unverified_wire::an_id_the_index_does_not_bind_is_still_an_honest_404_the_classifier_narrows_the_404_it_does_not_abolish_it` | The unrelated ID returns 404 `page_not_found` while the bound page is in limbo. |
| frameworks/ktor/AbsenceUnverifiedWireTest.kt | a retired permalink is an uncached 410 and same-root reappearance reclaims it as a 302 | `absence_unverified_wire::a_retired_permalink_is_an_uncached_410_and_same_root_reappearance_reclaims_it_as_a_302` | The operator proof yields 410 `page_retired`, `no-store` and a message containing `doc.md`. The same ID and root reclaim the permalink as an unfollowed 302. |
| frameworks/ktor/RestRoutingTest.kt | the shared permalink dispatcher classifies bare, rooted, decorative trailing, and malformed paths | `rest_routing::the_shared_permalink_dispatcher_classifies_bare_rooted_decorative_trailing_and_malformed_paths` | Bare and rooted paths get 302 with the canonical location, including the trailing-slash cases. The stale-slug cases get 302. Malformed requests get 400 with the original rejected ID or `invalid_page_id` checks. |
| frameworks/ktor/RestRoutingTest.kt | the shared permalink dispatcher pins invalid, mount, deleted, and raw-canonical cases | `rest_routing::the_shared_permalink_dispatcher_pins_invalid_mount_deleted_and_raw_canonical_cases` | Covers bad and unknown IDs, the uppercase UUID's canonical location, both empty mount forms, the removed `r` form and the two refused encoded targets. |
| frameworks/ktor/MarkdownRouteTest.kt | a found permalink keeps its redirect, while a followed Markdown URL serves the source | `markdown_route::a_found_permalink_keeps_its_redirect_while_a_followed_markdown_url_serves_the_source` | A Markdown request to the bare permalink returns 302 with the canonical `Location` including `?mode=read`, `Vary: Accept`, and `no-store`. The test observes the unfollowed redirect. |
| frameworks/mcp/McpRootPinTest.kt | a policy-hidden page uses ordinary not-found vocabulary over MCP and REST | `mcp_root_pin::a_policy_hidden_page_uses_ordinary_not_found_vocabulary_over_mcp_and_rest` | On the already indexed `doc.md`, the policy hides reads with and without a pin. MCP returns tool errors containing `not_found`, both REST reads and both permalinks return 404 containing `page_not_found`, and all six responses omit `absence_unverified`. |
| frameworks/mcp/McpRootPinTest.kt | read_page root=docs (registered, holds it) succeeds; root=ghost&#124;a/b -> invalid_root | `mcp_root_pin::read_page_root_docs_registered_holds_it_succeeds_root_ghost_a_b_invalid_root` | With the READ_ONLY bearer, `docs` makes the page readable and both the unregistered `ghost` and malformed `a/b` return tool errors containing `invalid_root`. |
| frameworks/mcp/McpRootPinTest.kt | REST contrast: ?root=ghost READ is 404 page_not_found (deferred), while MCP root=ghost is invalid_root | `mcp_root_pin::rest_contrast_root_ghost_read_is_404_page_not_found_deferred_while_mcp_root_ghost_is_invalid_root` | The same READ_ONLY bearer and composed module produce MCP `invalid_root` and REST 404 `page_not_found` for `ghost`. |

Related rows in other ledgers

- `RootPinRestTest.kt:78` (`domain/service.md:1806`). Closed by `conformance::root_pin_rest::fixture_1_a_bare_read_is_503_resolve_id_map_first_sees_notes_the_page_is_under_main_limbo`.
- `RootPinRestTest.kt:95` (`domain/service.md:1807`). Closed by `conformance::root_pin_rest::fixture_1_b_pinned_read_root_docs_is_200_coherent_stale_snapshot_hit_no_durable_check`.
- `RootPinRestTest.kt:255` (`domain/service.md:1813`). Closed by `conformance::root_pin_rest::fixture_4_f_a_rooted_get_p_docs_x_that_loses_the_unbind_race_is_410_retired_never_404`.
- `RootPinRestTest.kt:277` (`domain/service.md:1814`). Closed by `conformance::root_pin_rest::read_root_pins_main_200_notes_non_owner_404_ghost_404_a_b_malformed_400`.
- `BareArmFailClosedTest.kt:55` (`domain/service.md:462`, `domain/service.md:1816`). Closed by `conformance::bare_arm_fail_closed::r31_a_single_registered_tombstone_no_live_bare_p_410_bare_rest_read_404_bare_propose_stale_base`.
- `BareArmFailClosedTest.kt:80` (`domain/service.md:463`, `domain/service.md:1817`). Closed by `conformance::bare_arm_fail_closed::r31_two_registered_tombstones_no_live_bare_p_300_disambiguating_which_tombstone_d7_rank_order`.
- `BareArmFailClosedTest.kt:99` (`domain/service.md:464`, `domain/service.md:1818`). Closed by `conformance::bare_arm_fail_closed::r20_r21_r22_r22b_live_in_notes_a_registered_tombstone_in_main_the_fail_closed_mixed_arms`.
- `AmbiguousPageIdWireTest.kt:115` (`domain/service.md:457`, `domain/service.md:1798`). Closed by `ambiguous_page_id_wire::query_pin_cases`.
- `AmbiguousPageIdWireTest.kt:192` (`domain/service.md:460`, `domain/service.md:1801`). Closed by `ambiguous_page_id_wire::bare_permalink_p_id_of_an_ambiguous_live_id_300_one_link_per_candidate_rank_order`.
- `AmbiguousPageIdWireTest.kt:221` (`domain/service.md:461`, `domain/service.md:1802`). Closed by `ambiguous_page_id_wire::bare_permalink_p_id_of_an_ambiguous_retired_id_300_the_tombstone_disambiguation`.
- `MultiRootRuntimeTest.kt:463` (`domain/root.md:69`). Closed by `multi_root_runtime::a_root_unavailable_since_boot_no_watcher_health_names_it_and_its_persisted_binding_answers_503_not_404`.
- `MultiRootRuntimeTest.kt:547` (`domain/service.md:517`). Closed by `multi_root_runtime::a_live_cross_root_alias_whose_target_root_is_down_keeps_the_promise_by_path_503_docs_redirects_then_the_permalink_503s`.
- `MultiRootRuntimeTest.kt:580` (`domain/service.md:518`). Closed by `multi_root_runtime::a_live_cross_root_alias_whose_target_root_is_up_but_whose_page_is_unwitnessed_by_path_503_absence_unverified`.
- `RestRedirectTest.kt:38` (`domain/service.md:519`). Closed by `rest_redirect::moving_a_page_301s_its_old_docs_url_to_the_new_one_one_hop_recorded_at_rescan`.
- `RestRedirectTest.kt:67` (`domain/service.md:520`, `domain/service.md:736`). Closed by `rest_redirect::redirect_from_a_root_qualified_alias_url_is_one_301_hop_to_the_canonical_url_the_rootless_form_is_a_miss`.
- `RestRedirectTest.kt:80` (`domain/service.md:521`, `domain/service.md:737`). Closed by `rest_redirect::an_alias_to_a_collision_loser_301s_to_its_p_root_id_permalink_its_one_durable_url`.
- `RestRedirectTest.kt:190` (`domain/service.md:738`). Closed by `rest_redirect::browse_file_path_302s_the_exact_content_relative_file_path_to_the_canonical_url`.
- `ProposalContentPolicyTest.kt:59` (`domain/service.md`). The facade half is `guard_policy::hidden_live_and_retired_content_stays_an_ordinary_rest_miss_including_assets`. Rust-only coverage of the Kotlin wire half is `conformance::proposal_content_policy_wire::rust_only::hidden_page_and_asset_are_404_no_store_before_and_after_retirement`.
- `ProposalContentPolicyTest.kt:126` (`domain/service.md:3295`). hidden proposals disclose nothing and remain pending until the target is re-included (no longer deferred: closed by `guard_policy::hidden_proposals_disclose_nothing_and_remain_pending_until_the_target_is_re_included`)
- `GuardedApplicationFactoryTest.kt:53` (`domain/service.md`, guarded read facade). Closed by `guarded_application_factory::the_returned_graph_keeps_the_supplied_holders`.
- `GuardedApplicationFactoryTest.kt:71` (`domain/service.md`, guarded read facade). Closed by `guarded_application_factory::a_known_page_refuses_after_the_supplied_root_becomes_unavailable`.

## GuardedReadFacade search, tree, preview, history, asset and snapshot reads

The census assigns no Kotlin declarations or assertion gaps to this slice. No existing test row changes disposition.
Rust-only facade tests cover read authorization and its resource strings, pinned search registration and availability
before query parsing, tree refresh on availability and registry rank, read-only preview, and access to the entire
published snapshot. They also cover history provider selection and result order, the ungated per-root Git flag, an `Internal` with the JVM's message for an unregistered root's Git capability lookup,
history and diff re-probes that mark lost roots, live diff failure sources, and asset membership, file visibility, fresh bytes, missing bytes, live I/O and root loss. An authorized history or diff on a root already marked down returns `RootUnavailable` with its recorded cause before any probe or provider call.

Skipping the history re-probe made
`history_reprobes_after_a_command_failure_and_marks_a_root_lost_during_the_call` receive the original command
failure as `Internal` where it expected `RootUnavailable(Vanished)`. The restored test also checks the shared mark
by making a subsequent pinned lookup against a carried page.

`RouteSupport.kt:372-456` maps denial and root unavailability. `HistoryRoutes.kt:83-85` maps an unknown revision
to 404 only for diff; the adapter-specific source stays in the live root's error chain. Other backend failures
reach the catch-all 500 in `KtorServer.kt:605-614`. Search store failures also reach the
`PlainbaseMcpServer.kt:352-355` tool error handler.

## IndexProposalBaseReader.kt

The census assigns no Kotlin tests or assertion gaps to this reader. Rust-only tests in
`index_proposal_base_reader.rs`:

- `unavailable_proposal_base_is_root_down`. Reading through the bare `read` collapses a downed root to
  `ConfirmedAbsent`. The classified read preserves `RootDown`.
- `proposal_bytes_keep_durable_absence_and_fresh_content_distinct`. A durable binding makes missing
  bytes unverified. An unbound miss is confirmed, and present bytes pass through verbatim.
- `path_of_follows_only_the_pinned_roots_visible_page_in_the_latest_snapshot`. A published move
  changes the path in the pinned root. Hidden or missing pages stay hidden even when another root
  publishes the same ID.
- `unreadable_pages_and_assets_still_occupy_only_eligible_file_paths`. Unreadable pages and assets
  collide by eligible rooted file path. Directories, URL slugs, other roots and hidden paths do not
  collide. Hidden and unconfigured targets short-circuit before the store read.
- `read_failures_keep_their_type_and_the_missing_store_message`. A live read failure retains its IO
  type and message. Missing store wiring returns the original message through the port's `Other` error.

Read failures in propose, rebase and drift propagate to the REST catch-all in
`KtorServer.kt:605-614`. The MCP propose handler uses the tool error funnel in
`PlainbaseMcpServer.kt:341-355`. In apply recovery, a read failure escapes the recovery call in
`ProposalService.kt:256-261` before it can rethrow the original apply failure. The same failure
aborts boot reconciliation at `Application.kt:508` and reaches the startup catch at `Application.kt:527-532`.

## DiscussionReadProjection.kt

The census assigns no Kotlin tests or assertion gaps to this job. See [the testkit ledger](../testkit/discussion.md) for `DiscussionPageSupplierCacheTest.kt` and `DiscussionWireGoldenTest.kt`.

| Rust-only test in `discussion_read_projection::tests` | Coverage |
| --- | --- |
| `failed_reparse_projects_stable_reason_in_list_and_detail` | Writes a failed reparse row over an existing row. Both root list and detail expose `read_failure` and mask private metadata. Replacing that reason with the stored cause failed the list assertion with the injected path. |
| `lists_keep_scope_projected_state_case_and_scan_cursor` | Rooted page identity, current path and by-path fallback, projected-state filtering with exact case, list ordering and cursors, default starter fields, incomplete masking, orphaning, and both typed refusals. |
| `quote_hits_skip_io_and_misses_only_keep_the_last_page` | Moved and exact byte ranges and content hashes over UTF-8 text after frontmatter. A valid persisted match avoids a page read, consecutive misses on one page share a read, and returning to an evicted page rereads it. |
| `unreadable_outcomes_keep_public_reasons_and_typed_read_failures` | Missing anchor, stored and default unreadable reasons, unresolved live bindings, classified absence, root loss, and a typed store I/O source. |
| `ambiguous_candidates_and_changed_placements_have_no_matched_range_hash` | Candidate order, 20-item cap, count and truncation flag, heading and line placement, and null matched-range fields. |
| `detail_uses_current_page_links_and_keeps_original_anchor_and_comment_window` | Current-path HTML and marker-path fallback, original and reattachment anchors, actor keys, explicit null commit, comment cursor, edit time, retraction and raw Markdown. |
| `epoch_millis_match_the_jvm_utc_formatter` | Nine JVM-generated timestamp cases, including expanded years and the full signed epoch-millisecond extremes, plus flooring a negative fractional millisecond. |

`RouteSupport.kt:401,451,453` maps root loss, read refusals and discussion read failures.
`PlainbaseMcpServer.kt:219-233` handles discussion read failures and refusals. Other page-store failures
reach the REST catch-all in `KtorServer.kt:605-614` or the MCP failure funnel.

## GuardedProposalFacade.kt

The census assigns no Kotlin tests or assertion gaps to this portion of the facade. Rust-only tests in
`guarded_proposal_facade.rs` use the real `IndexProposalBaseReader` and SQLite proposal repository:

- `standalone_mermaid_cannot_reserve_content` checks the stable refusal, no row and no page-id mint.
  On an available root, the Mermaid refusal takes precedence over content-policy exclusion for `.hidden/flow.mmd`.
  Removing the Mermaid check made the test receive `Created` for `diagrams/flow.mmd`.
- `create_patches_only_the_minted_id_and_keeps_prebaked_bytes` checks the stored root, path, author,
  and exact bytes for explicit and already-baked creates, including CRLF and non-ASCII body text.
- `create_refuses_excluded_paths_and_invalid_identity_without_a_row` checks content scope before minting,
  caller-supplied frontmatter identity, and the stable refusal for an invalid UTF-8 frontmatter block.
- `edit_checks_durable_ties_and_keeps_the_pinned_snapshot_target` checks ambiguity, a rejected pin,
  client path mismatch, staleness against live bytes, rooted audit resources, and a snapshot publication
  between capture and persistence. List and detail still derive drift from the latest snapshot.
- `edit_distinguishes_unwitnessed_bytes_root_health_and_diagnostic_errors` checks typed unverified absence,
  recorded outage cause and a raw read cause carried only as an `Internal` diagnostic.
- `authorization_precedes_author_lookup_and_proposal_disclosure` checks gate resources, denial before a
  failing label lookup or a page-id mint, and one audit row per denied mutation.
- `editability_denial_precedes_availability` checks the rooted policy denial for edit and create before
  an outage is disclosed, and the typed outage for a create whose policy grants access.
  On an unavailable root, a create at `flow.mmd` reports `RootUnavailable` before the Mermaid refusal.
- `missing_policy_hides_rows_and_reject_only_updates_an_eligible_pending_row` checks list, detail and
  rejection visibility, retained pending state, the no-frontmatter patch, review of a down root and the
  persisted rejection attribution and comment. A second rejection leaves the first decision intact.

`ProposalRoutes.kt:74-158` uses the `RouteSupport.kt:372-456` guard for denial, root unavailable,
unverified absence and ambiguity. Unexpected policy, label, repository and base-reader failures reach
`KtorServer.kt:605-614`, which logs the cause and sends `internal_error` with `Internal server error`.
MCP propose, list and detail use `PlainbaseMcpServer.kt:331-356`, which retains the typed mappings and
logs unexpected causes while sending `internal` with `Internal error`.

## GuardedMutatingFacade.kt

The census assigns no Kotlin declarations or assertion gaps to the save slice. The tests below are Rust-only.
They exercise the facade with the real policy, rooted resolver, absence classifier, index builder, write pipeline,
and SQLite audit and recovery repositories. Content, history, and the guarded proposal entry point are injected.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| GuardedMutatingFacade.kt | Rust-only | `revoked_agent_keeps_agent_identity_and_cannot_save_or_file_a_proposal`, `revoked_agent_downgrades_to_a_proposal_when_auth_is_off` | A revoked COMMIT agent keeps its agent identity and reaches the proposal gate. With auth enforced, it records one denied agent audit and produces neither a write nor a proposal edit. With auth off, it records one allowed agent audit, submits one edit for `docs`, and returns `DegradeStaleBase` with bytes and history untouched. The fall-through mutation returned a direct write with auth off and failed the audit-resource assertion with auth enforced. |
| GuardedMutatingFacade.kt | Rust-only | `anonymous_denial_precedes_ambiguity_absence_and_availability_disclosure` | Each anonymous request denies and audits before a page or root outcome reaches the caller. |
| GuardedMutatingFacade.kt | Rust-only | `authorized_save_preserves_ambiguity_unverified_absence_and_root_loss` | Authorized requests see ranked candidates, typed unverified absence, and the recorded root-loss cause. |
| GuardedMutatingFacade.kt | Rust-only | `editability_denial_precedes_a_known_root_outage` | A rooted editability refusal takes precedence over an outage. |
| GuardedMutatingFacade.kt | Rust-only | `bare_tombstone_reports_page_deleted_and_an_unbound_pin_reports_page_not_found` | A proven bare deletion carries null conflict fields. A pin that no longer owns the id cannot write to another live root. |
| GuardedMutatingFacade.kt | Rust-only | `a_snapshot_miss_rechecks_a_bare_claim_retired_during_authorization` | Retiring a live claim after root selection and before absence classification still produces the bare deletion conflict. |
| GuardedMutatingFacade.kt | Rust-only | `direct_agent_save_validates_the_pin_and_uses_its_page_path_and_agent_identity` | A pinned in-glob commit targets the selected root, commits once with both agent identities, and audits once. |
| GuardedMutatingFacade.kt | Rust-only | `a_glob_in_another_root_downgrades_with_the_resolved_pin_and_exact_edit_bytes` | The other root's glob cannot authorize a write. The proposal receives the pinned root, exact bytes, base hash and rationale, returns the diff, and owns the single audit. |
| GuardedMutatingFacade.kt | Rust-only | `proposal_mode_downgrade_preserves_stale_base_and_proposal_apply_preserves_attribution` | The proposal's stale-base outcome survives. A reviewed edit goes straight to the pipeline in open mode with the supplied author and committer. |
| GuardedMutatingFacade.kt | Rust-only | `direct_save_checks_honored_id_and_preserves_written_but_unindexed` | Direct id tampering leaves bytes alone. A post-write failure returns the durable outcome with its cause and retains the recovery row. |
| GuardedMutatingFacade.kt | Rust-only | `accepted_uuid_spellings_compare_canonically_and_non_uuids_compare_as_raw_values` | The facade compares accepted UUID spellings by identity and compares all other optional values as raw text. |
| GuardedMutatingFacade.kt | Rust-only | `direct_agent_save_refuses_an_unavailable_root_without_writing` | An in-glob COMMIT save returns `RootUnavailable(Vanished)` with unchanged content, no history call, no proposal, and one allowed page audit. Removing the `DirectCommit` availability check replaced the bytes and returned `WrittenButUnindexed`, failing the unchanged-content assertion. |
| GuardedMutatingFacade.kt | Rust-only | `agent_save_reports_unverified_absence_for_a_bound_page_missing_from_the_snapshot` | An agent save for a live binding missing from the snapshot returns `AbsenceUnverified` with the owning root and page id, unchanged content, no history call, no proposal, and one allowed page audit. Returning `PageNotFound` early for the agent snapshot miss failed the outcome assertion. |

`PageWriteRoutes.kt:110-135` maps save outcomes. `RouteSupport.kt:372-456` catches denial, root unavailability,
unverified absence and ambiguity by type. Port faults and wiring or proposal invariant failures reach the catch-all
at `KtorServer.kt:605-614`. On apply, the save error first passes through the APPLYING recovery and rethrow at
`ProposalService.kt:256-262`; `GuardedProposalFacade.kt:231-246` calls the pinned save from that recovery scope.

## GuardedMutatingFacade.kt create

The census assigns this slice no Kotlin declarations or witness gaps. These Rust-only tests use the guarded facade,
real policy and pipeline, and SQLite audit and recovery stores. Content, history, and proposal dispatch are injected.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| GuardedMutatingFacade.kt | Rust-only | `proposal_apply_create_bypasses_agent_downgrade_and_preserves_attribution` | An agent applying in open mode writes the approved bytes to the requested root, retains distinct author and committer, and records one rooted CREATE audit. Applying the normal agent decision returned `DegradedToProposal` instead of `DirectCreated(Written)` and failed this test. |
| GuardedMutatingFacade.kt | Rust-only | `direct_agent_create_writes_verbatim_with_agent_author_and_committer` | An in-glob COMMIT agent writes the exact bytes, returns the pipeline hash and commit, and uses the agent snapshot for both Git identities. |
| GuardedMutatingFacade.kt | Rust-only | `create_downgrade_pins_the_requested_root_and_baked_id_and_bytes` | A matching path in another root's glob downgrades with the requested root, target path, minted id, exact bytes and rationale. It returns the proposal id and diff, audits once at the proposal gate, and leaves both roots untouched. |
| GuardedMutatingFacade.kt | Rust-only | `read_only_and_revoked_agents_are_denied_at_the_create_proposal_gate` | Read-only and revoked agents reach the guarded proposal gate as agents and receive one denied CREATE audit without a write or proposal. |
| GuardedMutatingFacade.kt | Rust-only | `create_downgrade_preserves_proposal_refusals_and_reports_stale_base_as_internal` | Invalid content and invalid location keep their distinct outcomes and exact proposal messages. The unexpected stale-base outcome returns the internal error with the original diagnostic. |
| GuardedMutatingFacade.kt | Rust-only | `direct_create_authorization_precedes_availability_and_availability_precedes_diagram_refusal` | A denied create reports editability before a known outage. An authorized create in the same outage reports typed root unavailability before the diagram refusal. Neither creates bytes. |
| GuardedMutatingFacade.kt | Rust-only | `authorized_creates_refuse_standalone_diagrams_before_root_policy_and_enforce_policy_on_apply` | An in-glob agent receives the exact standalone Mermaid refusal even when the root policy also excludes the file. Proposal apply still enforces the root content policy and preserves its exact refusal. |

`PageCreateRoutes.kt:189-205` maps create outcomes and runs in the guard whose typed denial and root-unavailable
catches are in `RouteSupport.kt:372-411`. Proposal application invokes create at `GuardedProposalFacade.kt:247-259` and
passes failures through APPLYING recovery and rethrow at `ProposalService.kt:256-262`. The impossible create stale-base
outcome and missing wiring reach the catch-all at `KtorServer.kt:605-614`.

## GuardedProposalFacade.kt apply

The census assigns no Kotlin tests or assertion gaps to this slice. These Rust-only tests use the real
proposal service and SQLite repository, with an injected mutator and guarded base reader.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| GuardedProposalFacade.kt | Rust-only | `approve_preserves_the_pinned_edit_and_durable_reindex_warning` | The edit uses the stored root even with the same id bound elsewhere, passes through the exact bytes and both Git identities, and keeps the deferred-index warning and durable APPLIED reason. Collapsing `WrittenButUnindexed` into `Written` dropped the persisted reason. |
| GuardedProposalFacade.kt | Rust-only | `approve_passes_the_stored_create_and_keeps_the_commit` | An agent approving in open mode sends the stored id, root, path, bytes, attribution and proposal-apply origin to guarded create. A clean success retains the hash and commit without a deferred-index warning. |
| GuardedProposalFacade.kt | Rust-only | `decisions_authorize_before_disclosure_and_hide_ineligible_proposals` | Unauthorized approval and rebase use their distinct audit resources. Missing policy hides a stored row without changing its status. |
| GuardedProposalFacade.kt | Rust-only | `approval_checks_status_then_editability_then_availability_before_claiming` | A pending proposal on an unavailable root stays pending. A read-only root gets the audited EDIT refusal ahead of its outage. A decided row returns its status even during the outage. |
| GuardedProposalFacade.kt | Rust-only | `rebase_leaves_a_conflict_durably_intact_during_an_outage` | A missing edit maps to a rebasable conflict with null current fields. An outage blocks terminal target-gone stamping. Rebase after recovery refreshes the path and base hash while preserving proposed bytes. |
| GuardedProposalFacade.kt | Rust-only | `corrupt_create_returns_its_diagnostic_and_recovers_the_claim` | A stored create without an id returns the original diagnostic and recovers the claimed row to PENDING. |
| GuardedProposalFacade.kt | Rust-only | `write_bridges_preserve_the_full_outcome_and_refuse_downgrades` | Save and create preserve the entire deferred-index write outcome, including its cause. An id mismatch becomes an unsupported edit, and each impossible downgrade returns the matching diagnostic. |

`ProposalRoutes.kt:163-226` maps approval and rebase outcomes. `RouteSupport.kt:372-456` catches
the typed policy, availability and write failures. The Kotlin recovery at `ProposalService.kt:256-262`
runs before an unexpected write failure reaches the catch-all in `KtorServer.kt:605-614`, which logs the
diagnostic and sends the generic `internal_error` envelope.

## GuardedMutatingFacade.kt asset

The census assigns no Kotlin declarations or witness gaps to this slice. The Rust-only tests use real policy,
root resolution, absence classification, index building and SQLite audit rows, with injected content and faults.
The authorized reindex tests also run the real SearchIndexer and FTS5 provider.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| GuardedMutatingFacade.kt | Rust-only | `asset_authorization_precedes_ambiguity_availability_and_absence` | An anonymous request is denied and audited before the ambiguous id, unverified absence or known outage can be disclosed. An authorized request receives the distinct typed outcomes. |
| GuardedMutatingFacade.kt | Rust-only | `asset_revalidates_pins_and_preserves_the_agent_edit_gate` | A read-only agent receives the rooted EDIT denial. A pin to a non-owner and a bare retired id both return PageMissing without reading the page. |
| GuardedMutatingFacade.kt | Rust-only | `asset_recheck_distinguishes_a_bound_miss_a_lost_root_and_a_read_failure` | Rechecking an indexed page distinguishes unverified absence, root loss and unreadable content without writing an asset. |
| GuardedMutatingFacade.kt | Rust-only | `asset_publishes_exact_bytes_with_one_edit_audit_and_skips_rebuild_for_a_duplicate` | The accepted pin selects the page folder and publishes the URL, hash and exact bytes under one EDIT audit, with no history commit. A published duplicate neither clobbers bytes nor rescans. |
| GuardedMutatingFacade.kt | Rust-only | `asset_keeps_durable_bytes_on_rebuild_error_or_panic_and_repairs_an_orphan` | A post-write error or unwind returns WrittenButUnindexed with the bytes intact. A failed orphan repair preserves Exists, and a later retry publishes the original asset. |
| GuardedMutatingFacade.kt | Rust-only | `root_loss_after_asset_write_preserves_whether_this_request_wrote_bytes` | A rebuild that marks the root down and carries its section returns WrittenButUnindexed after a write, or typed RootUnavailable after a duplicate. |
| GuardedMutatingFacade.kt | Rust-only | `asset_preserves_store_refusals_and_rebuilds_only_when_the_authority_may_have_written` | Parent loss, a rejected path, a typed write-entry outage and a non-durable failure retain their outcomes without a rebuild. A durable-but-unmirrored result attempts a rebuild and returns WrittenButUnindexed. |
| GuardedMutatingFacade.kt | Rust-only | `rescan_audits_manage_before_rebuild_and_publishes_the_snapshot_for_an_admin` | A viewer's denied MANAGE is audited without scanning. An admin's allowed MANAGE produces and returns the new published snapshot. |
| GuardedMutatingFacade.kt | Rust-only | `reindex_audits_before_reporting_overlap_and_releases_on_success` | With the first request parked inside the real search rebuild, a denied caller is audited and an authorized overlap returns InFlight. A second authorized overlap is still refused with InFlight. The first call and the next authorized call both return Done(1). |
| GuardedMutatingFacade.kt | Rust-only | `reindex_releases_latch_after_an_error`, `reindex_releases_latch_after_a_panic` | With the drop guard's release omitted, both tests reached their retry assertion and returned InFlight instead of Done(1). The release runs on both typed failure and unwind. |

The asset route maps the outcomes at `PageWriteRoutes.kt:172-214`. The classified disk-read error becomes
Unreadable inside the facade. Typed failures from authorization, root resolution and the store's write entry
propagate as in the shared route guard. A successful write stays durable when the follow-up rebuild fails or
loses its root. Admin rescan and reindex keep the MANAGE gate and leave rebuild failures to the admin route.

## Guarded admin creation

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| none (Rust-only) | Missing user during reset-token lookup after create | `guarded_admin_facade::tests::create_user_returns_internal_when_the_reset_lookup_cannot_see_the_committed_user` | The insert commits before the missing lookup. The facade returns the internal error with the original message and leaves the inserted row present. |
| none (Rust-only) | Hasher failure while creating a user | `guarded_admin_facade::tests::create_user_returns_internal_after_auditing_manage_when_hash_fails` | The MANAGE check writes its audit row before the hash runs; a failing hasher then makes create_user return the internal error carrying the credential failure, with no user written and exactly one audit row. |

## GuardedDiscussionFacade.kt

The tests below run in `guarded_discussion_facade::tests` over the real enforced `PolicyService` (a role stub for the
builtin owner, a token stub no human or anonymous decision consults, a recording audit repository), real
`RootRegistry` and `RootAvailability`, and strict stubs behind the facade's private collaborator traits: claims,
writer, page resolver, absence classifier, snapshot source, author labels and projection. Like the Kotlin MockK
stubs, the absence stub matches the snapshot and the store by identity. The other eight crate-module rows are at the
end of this file; the three that run over the real `DiscussionWorld` are in `testkit/ktor.md`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | preview checks read-only topology before page or discussion I O without an audit | `guarded_discussion_facade::tests::preview_checks_read_only_topology_before_page_or_discussion_i_o_without_an_audit` | `Denied` with `RootNotEditable`; no audit row, page read or claim. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | preview resolves a quote from the same page snapshot without an audit | `guarded_discussion_facade::tests::preview_resolves_a_quote_from_the_same_page_snapshot_without_an_audit` | Same page bytes and agent quote; hash, byte range, `narrowed` and quote text; no audit row or write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | start audits the resolved page root and uses its current indexed path | `guarded_discussion_facade::tests::start_audits_the_resolved_page_root_and_uses_its_current_indexed_path` | A real one-page snapshot replaces the mocked page; one `docs:{pageId}/discussions` audit and one `Start` with the indexed path. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | missing ownership facts allow an audit but never call the writer | `guarded_discussion_facade::tests::missing_ownership_facts_allow_an_audit_but_never_call_the_writer` | Both cases from `tests/fixtures/guarded_discussion_facade/missing_ownership_facts.tsv`; one allowed rooted audit each, no write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | a known holder and an uninspectable second claimant use a bare audit and refuse | `guarded_discussion_facade::tests::a_known_holder_and_an_uninspectable_second_claimant_use_a_bare_audit_and_refuse` | `content_unreadable` after one bare audit, no write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | two confirmed holders require a pin and never choose a root by order | `guarded_discussion_facade::tests::two_confirmed_holders_require_a_pin_and_never_choose_a_root_by_order` | `ambiguous_discussion_id` with candidates `docs`, `shared`; one bare audit, no write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | an unknown third claimant keeps precedence over two confirmed holders | `guarded_discussion_facade::tests::an_unknown_third_claimant_keeps_precedence_over_two_confirmed_holders` | `content_unreadable` ahead of the ambiguity; one bare audit, no write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | invalid and unbound pins are refused only after a bare allowed decision | `guarded_discussion_facade::tests::invalid_and_unbound_pins_are_refused_only_after_a_bare_allowed_decision` | Both cases from `tests/fixtures/guarded_discussion_facade/invalid_and_unbound_pins.tsv`; one bare allowed audit each, no write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | missing author and starter facts refuse after an allowed gate | `guarded_discussion_facade::tests::missing_author_and_starter_facts_refuse_after_an_allowed_gate` | Edit `comment_not_found`, resolve `content_unreadable`, two allowed audits, no write. Mapping an EDIT to `content_unreadable` failed this test and the missing-ownership one. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | known unreadable and incomplete facts refuse after one allowed decision | `guarded_discussion_facade::tests::known_unreadable_and_incomplete_facts_refuse_after_one_allowed_decision` | Both cases from `tests/fixtures/guarded_discussion_facade/known_degraded_facts.tsv`; status and code, one allowed audit, no write. |
| GuardedDiscussionFacade.kt | Rust-only | `guarded_discussion_facade::tests::a_stale_content_hash_refuses_preview_and_start_with_page_changed` | No ported case sends a hash the page bytes no longer match. The request cites the revision the snapshot still indexes while the file moved on: preview fails with 409 `page_changed`, start answers it after its allowed audit, and nothing is written. Checking the indexed hash instead of the bytes read failed this test. |

Every failure the facade returns is caught by type above it, as in Kotlin: REST `guarded` (`RouteSupport.kt:375`, `:401`,
`:411`, `:451`, `:453`) maps denial, root loss, unverified absence, read refusals and read failures, and MCP uses
`catchingDiscussionErrors` (`PlainbaseMcpServer.kt:219-233`), whose read refusals become `discussionRefusalResult`.
Labeler, subject-key, selection-resolver, store-lookup and other port failures are `Internal`, the REST catch-all at
`KtorServer.kt:605-614` and MCP `internal`. A topology lookup answering `Policy`, which the read gate never returns, is
the same `Internal` with Kotlin's message. The facade has no catch of its own, so it has no containment site.

## GuardedDiscussionFacade.kt, remaining crate-module tests

These run on the fixture described in the GuardedDiscussionFacade.kt section above. The page resolver stub also answers
scripted pinned resolutions, and `fixture_with` replaces the policy's discussions-enabled predicate as the Kotlin
fixture's `discussionsEnabledOf` does. Kotlin verifies the spied projection and its page resolver (`pages.resolve`); the
Rust projection stub records every call, and the page resolver is reached only through it, so an empty call list covers
both.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | enforced anonymous receives one denied audit before a target refusal | `guarded_discussion_facade::tests::enforced_anonymous_receives_one_denied_audit_before_a_target_refusal` | The pinned claim answers `Present(Unknown)`; the anonymous comment returns `Denied` with `Policy` after one denied `docs:discussion/{id}/comment` audit, and nothing is written. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | availability is checked after the bare decision on uncertain claimants | `guarded_discussion_facade::tests::availability_is_checked_after_the_bare_decision_on_uncertain_claimants` | With `shared` uninspectable and marked vanished, the unpinned comment returns `RootUnavailable` naming `shared` after one bare allowed audit, and nothing is written. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | a pinned failed row retains its root and a purge may use the raw writer | `guarded_discussion_facade::tests::a_pinned_failed_row_retains_its_root_and_a_purge_may_use_the_raw_writer` | An admin purge of a pinned comment whose claim answers `Present(Unknown)` returns `Done`, with one `PURGE` audit on `docs:discussion/{id}/comment/{commentId}` and exactly one write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | read-only and object topology deny before an unavailable root or store lookup | `guarded_discussion_facade::tests::read_only_and_object_topology_deny_before_an_unavailable_root_or_store_lookup` | Both cases from `tests/fixtures/guarded_discussion_facade/read_only_and_object_topology.tsv`, each on a root marked vanished: `RootNotEditable` and `DiscussionsUnsupported` denials, one denied audit each, no claim and no write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | disabled pins deny every write and preview before claims author or bytes | `guarded_discussion_facade::tests::disabled_pins_deny_every_write_and_preview_before_claims_author_or_bytes` | The eight pinned writes return `Denied` with `DiscussionsDisabled` and leave eight denied `docs:` audits. The root list and detail answer `disabled_by_config`, the page list is empty and the preview is denied, with no further audit. No claim, projection call, write or page read. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | disabled-only unpinned ID operations keep allowed null-root audit then missing | `guarded_discussion_facade::tests::disabled_only_unpinned_id_operations_keep_allowed_null_root_audit_then_missing` | The seven unpinned writes answer 404 `discussion_not_found` after seven allowed bare audits; the unpinned detail is a 404 read refusal with no audit. No claim or write. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | disabled claimant cannot add ambiguity or unknown-root refusal to enabled ID lookup | `guarded_discussion_facade::tests::disabled_claimant_cannot_add_ambiguity_or_unknown_root_refusal_to_enabled_id_lookup` | With `shared` disabled, the unpinned admin comment returns `Done` after one `docs:discussion/{id}/comment` audit, and no claim is read for `shared`. |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | synthetic topology change exercises the defensive second detail check before projection | `guarded_discussion_facade::tests::synthetic_topology_change_exercises_the_defensive_second_detail_check_before_projection` | The predicate is true only on its first call. The pinned detail consults it exactly twice and answers `disabled_by_config` with nothing available, no audit, no write and no projection call. |

## Page read route input validation

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/ReadAuthzRouteTest.kt | enforced: an ALLOWED $suffix read of a MALFORMED id is 400 invalid_page_id | `read_authz_route::enforced_an_allowed_suffix_read_of_a_malformed_id_is_400_invalid_page_id` | Both `validate-links` and `metadata` refuse `1-1-1-1-1` with 400 `invalid_page_id` for the minted read-only agent. |

## Guarded application factory

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/GuardedApplicationFactoryTest.kt:112 | construction does not invoke the deferred proposal cycle or external writer | `guarded_application_factory::construction_does_not_invoke_the_deferred_proposal_cycle_or_external_writer` (partial) | Building the context leaves the supplied writer's journal and history ports and the proposal repository untouched. Exact entry into the concrete `WritePipeline` and `ProposalService`, including an early return before those ports, remains deferred to the coordinator and owning guard and domain code. The test-only unit has no method-entry seam. |
| frameworks/ktor/GuardedApplicationFactoryTest.kt:123 | the real session cookie is honored only by the BUILTIN-derived context | `guarded_application_factory::the_real_session_cookie_is_honored_only_by_the_builtin_derived_context` | Two fixture-backed modules send the same minted cookie to `/capture`, which answers 200 and text `ok`. BUILTIN enables builtin auth and resolves the expected human, cookie source and CSRF bytes. OFF disables builtin auth and resolves anonymous. Both disable proxy auth. |
| none (Rust-only) | enforced BUILTIN factory refuses an anonymous page read | `guarded_application_factory::rust_only::enforced_builtin_factory_refuses_an_anonymous_page_read` | An anonymous GET for a known indexed page receives 401 through the composed factory's enforced BUILTIN module. |
