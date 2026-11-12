# Ledger: domain/service

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/`, in any package, that exercises a
file of this unit.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.
Test names are verbatim, except that an em dash in a Kotlin name is written as a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| UnifiedDiffInvariantTest.kt | the three invariants hold for the canonical adversarial-tail cases | `unified_diff::tests::the_three_invariants_hold_for_the_canonical_adversarial_tail_cases` | ported, same eight input pairs |
| UnifiedDiffInvariantTest.kt | a non-UTF8 tail decodes leniently and still satisfies the invariants | `unified_diff::tests::a_non_utf8_tail_decodes_leniently_and_still_satisfies_the_invariants` | ported, same bytes |
| UnifiedDiffInvariantTest.kt | randomized line-sets satisfy the invariants | `unified_diff::tests::randomized_line_sets_satisfy_the_invariants` | ported as proptest, 300 cases, same generator shape, fixed proptest seed `RngSeed::Fixed(20_260_623)`. Kotlin's `Random(20260623)` is not reproduced, so the concrete inputs differ |
| UnifiedDiffLargeInputTest.kt | two large maximally-different documents diff within a bounded envelope (no OOM, no stall) | `unified_diff::tests::two_large_maximally_different_documents_diff_within_a_bounded_envelope_no_oom_no_stall` | ported, 40,000 lines per side, 60 s termination bound on a worker thread |
| UnifiedDiffGoldenTest.kt | PB-DIFF-1 canonical: pure-insert renders the frozen unified diff | `unified_diff::tests::pb_diff_1_canonical_pure_insert_renders_the_frozen_unified_diff` | ported, reads 3 golden files |
| UnifiedDiffGoldenTest.kt | PB-DIFF-1 canonical: pure-delete renders the frozen unified diff | `unified_diff::tests::pb_diff_1_canonical_pure_delete_renders_the_frozen_unified_diff` | ported, reads 3 golden files |
| UnifiedDiffGoldenTest.kt | PB-DIFF-1 canonical: single-line-change renders the frozen unified diff | `unified_diff::tests::pb_diff_1_canonical_single_line_change_renders_the_frozen_unified_diff` | ported, reads 3 golden files |
| UnifiedDiffGoldenTest.kt | PB-DIFF-1 canonical: multi-hunk renders the frozen unified diff | `unified_diff::tests::pb_diff_1_canonical_multi_hunk_renders_the_frozen_unified_diff` | ported, reads 3 golden files |
| UnifiedDiffGoldenTest.kt | PB-DIFF-1 canonical: empty-base renders the frozen unified diff | `unified_diff::tests::pb_diff_1_canonical_empty_base_renders_the_frozen_unified_diff` | ported, reads 3 golden files |
| UnifiedDiffGoldenTest.kt | PB-DIFF-1 canonical: content-to-empty renders the frozen unified diff | `unified_diff::tests::pb_diff_1_canonical_content_to_empty_renders_the_frozen_unified_diff` | ported, reads 3 golden files |
| UnifiedDiffGoldenTest.kt | PB-DIFF-1: a byte-identical base/proposed pair is the EMPTY STRING (rule 6) | `unified_diff::tests::pb_diff_1_a_byte_identical_base_proposed_pair_is_the_empty_string_rule_6` | ported, inline bytes |
| ProposalServiceTest.kt | proposeEdit resolves target_path from page_id and stores a PENDING row with a computed diff | deferred | asserts `unifiedDiff` is non-empty on a `ProposalService` result. Needs `ProposalService` and `ProposalRepository`, outside this unit |
| ProposalServiceTest.kt | the stored diff survives the live page converging on the proposed content (§0.13(i) freeze) | deferred | asserts the stored `diffArtifact` equals the created diff. Needs `ProposalService`, outside this unit |
| ProposalServiceTest.kt | rebase of a CONFLICTED edit re-pins base+diff over the intervening bytes; proposed_content unchanged; status PENDING | deferred | asserts the re-pinned `diffArtifact` equals `unifiedDiff(intervening, proposed)`. Needs `ProposalService` and `ProposalRepository`, outside this unit |
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | compares the service file list with the `EXPECTED_SERVICE_PATHS` fixture, which names `UnifiedDiff.kt`, `AdminFacade.kt` and `ApiTokenService.kt`. Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | compares the top-level declarations found by the Kotlin source scanner with the `EXPECTED_SERVICE_DECLARATIONS` fixture, which names the `AdminFacade.kt` and `ApiTokenService.kt` classes (:4493-4494, :4505). Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service non-class declaration inventory | not applicable | compares the top-level functions, properties and aliases with `EXPECTED_SERVICE_NON_CLASS_DECLARATIONS`, which names the `UnifiedDiff.kt` functions. Checks the Kotlin source tree, not behavior |
| ProposalGoldenTest.kt | propose-edit-pending.json: a 201 ProposeChangeResponse (edit) | deferred | calls `unifiedDiff` at :50 to build the frozen `unified_diff` field. Needs the protocol DTOs (`ProposeChangeResponse`) and the proposal fixtures, outside this unit |
| ProposalGoldenTest.kt | propose-create-pending.json: a 201 ProposeChangeResponse (create) | deferred | calls `unifiedDiff` at :51 (empty base). Needs the protocol DTOs and proposal fixtures, outside this unit |
| ProposalGoldenTest.kt | change-detail.json: a get_change ChangeDetail (all fields, decision fields null while pending) | deferred | puts the `unifiedDiff` from :50 into the frozen `ChangeDetail` shape at :86. Needs the protocol DTOs, outside this unit |
| ProposalGoldenTest.kt | reject-rejected.json: a 200 reject ChangeDetail (status REJECTED, decision fields populated) | deferred | puts the `unifiedDiff` from :50 into the frozen reject shape at :121. Needs the protocol DTOs, outside this unit |
| ProposalGoldenTest.kt | rebase-pending.json: a 200 RebasedResponse (status=PENDING, re-pinned base + recomputed diff) | deferred | asserts the recomputed `unifiedDiff` from :167 in `RebasedResponse` at :230. Needs the protocol DTOs, outside this unit |
| McpSurfaceTest.kt | propose_change is STRUCTURAL parity with POST /api/v1/changes (all fields except the freshly minted id) | deferred | asserts `mcp.unifiedDiff shouldBe rest.unifiedDiff` at :136 across the MCP and REST adapters. Needs the MCP and REST harness, outside this unit |
| acceptance/ForeverApiGoldenSuite.kt | PB-DIFF-1: the unified-diff algorithm output + its frozen format rules are frozen | deferred | runs the Kotest `UnifiedDiffGoldenTest` class through `SelectedSuite` and requires at least 7 tests (:238). The seven ported tests in this unit cover that class. The suite wrapper belongs to the acceptance harness |
| nativeTest/.../ProposalDtoNativeTest.kt | unifiedDiff completes on a large input under the image (no OOM, no stall) | `unified_diff::tests::unified_diff_completes_on_a_large_input_under_the_image_no_oom_no_stall` | ported, same 20,000 `base-N` and `prop-N` lines and the single `@@ ` assertion (:192-198). The test needs only the function; the Rust test is already native code under `cargo test` |
| frameworks/ktor/ProposalRouteTest.kt | the happy propose(edit)/list/get/reject round-trip | deferred | asserts `+New.` in the `unified_diff` of the 201 (:65) and of get_change (:76), the same stored diff. Needs `ProposalService` and the REST harness, outside this unit. The assertion is reproduced on the same base and proposed bytes by the extra test `unified_diff::tests::the_proposal_route_round_trip_edit_diff_shows_the_new_line` |
| frameworks/ktor/ProposalRouteTest.kt | the happy propose(create) path stores a PENDING create proposal over an empty base | deferred | asserts `+# New` at :117. Needs `ProposalService`, the REST harness and `FrontmatterPatcher`, outside this unit. The extra test `unified_diff::tests::the_proposal_route_create_diff_over_an_empty_base_shows_the_new_heading` diffs the request body over the empty base; the route diffs that body after the minted `id:` block is inserted in front, which the asserted line does not depend on. The 201 also needs the patcher to return Patched for that body; the patcher half, on the same body, is the extra test `frontmatter_patcher::tests::the_create_proposal_route_bodies_patch_verbatim` |
| frameworks/ktor/ProposalRouteTest.kt | §0.13(i) freeze-proof: the stored diff survives the live page converging on the proposed content | deferred | asserts `+Converged.` at :250 after the live page converges. The freeze itself needs `ProposalService` and the REST harness, outside this unit. Only the diff content is reproduced, on the same base and proposed bytes, by the extra test `unified_diff::tests::the_proposal_route_freeze_proof_edit_diff_shows_the_converged_line` |
| frameworks/ktor/ProposalRouteTest.kt | stale_base both branches: a matching base_hash succeeds; an UNPROVEN deletion is 503, a PROVEN one is stale_base | deferred | asserts `+Edited.` at :407. Needs `ProposalService`, the REST harness and the absence proofs, outside this unit. The assertion is reproduced on the same base and proposed bytes by the extra test `unified_diff::tests::the_proposal_route_stale_base_edit_diff_shows_the_edited_line` |
| frameworks/ktor/ProposalRouteTest.kt | BOM/CRLF in the source survives verbatim through the proposed_content BLOB (diff well-formed over it) | deferred | asserts `@@ -0,0` at :459, the empty-base header rule. Needs `ProposalService`, the REST harness and `FrontmatterPatcher`, outside this unit. The extra test `unified_diff::tests::the_proposal_route_bom_crlf_create_diff_has_an_empty_base_header` diffs the request body (BOM, CRLF) over the empty base; the route diffs that body after the minted `id:` block is inserted after the BOM, and any non-empty proposed side over an empty base gets the `@@ -0,0` header. The test asserts no stored bytes, but its 201 needs the patcher to return Patched on the BOM and CRLF body; the patcher half, with the exact output from the compiled Kotlin patcher, is the extra test `frontmatter_patcher::tests::the_create_proposal_route_bodies_patch_verbatim` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | MASTER: a COMMIT agent's identical PUT is a 200 direct commit IN-glob and a 202 degrade OUT-of-glob | deferred | asserts a non-empty `unified_diff` on the 202 degrade at :171. Needs the degrade path, `ProposalService` and the REST harness, outside this unit. The assertion is reproduced on the same base (`outDoc`) and proposed (`edited`) bytes by the extra test `unified_diff::tests::the_out_of_glob_degrade_edit_diff_is_not_empty` |
| UuidV7IdProviderTest.kt | mints canonical-shape version-7 ids (variant 10) | `uuid_v7_id_provider::tests::mints_canonical_shape_version_7_ids_variant_10` | ported, same character checks at indexes 14 and 19 |
| UuidV7IdProviderTest.kt | successive mints are distinct and time-ordered | `uuid_v7_id_provider::tests::successive_mints_are_distinct_and_time_ordered` | ported; the `<=` on the value text goes through `kt::cmp_utf16` |
| UuidV7ProposalIdProviderTest.kt | mints canonical-shape version-7 ids (variant 10) | `uuid_v7_proposal_id_provider::tests::mints_canonical_shape_version_7_ids_variant_10` | ported |
| UuidV7ProposalIdProviderTest.kt | successive mints are distinct and time-ordered | `uuid_v7_proposal_id_provider::tests::successive_mints_are_distinct_and_time_ordered` | ported |
| nativeTest/.../UuidV7DiscussionIdProviderNativeTest.kt | mints v7 ids with the RFC variant that parse back | `uuid_v7_discussion_id_provider::tests::mints_v7_ids_with_the_rfc_variant_that_parse_back` | ported, same assertions on both ids. The Kotlin native tier exists for `SecureRandom` under the image; the Rust test is already native code, but its randomness is getrandom read through the uuid crate, not a JDK provider |
| domain/discussion/DiscussionIdsTest.kt | the provider mints distinct valid ids | `uuid_v7_discussion_id_provider::tests::the_provider_mints_distinct_valid_ids` | ported, 1,000 of each kind, distinct by value and accepted by `of`. `ledger/domain/discussion.md` points this test and the native test above here |
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names the six id-provider files of the history-ids unit. Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `IdProvider`, `ProposalIdProvider`, `DiscussionIdProvider` and the three `UuidV7*` classes. Checks the Kotlin source tree, not behavior |
| FrontmatterPatcherTest.kt | case 10 - a block over the sanity bound is Refused(block_too_large) | `frontmatter_patcher::tests::case_10_a_block_over_the_sanity_bound_is_refused_block_too_large` | ported, same bound (8) and input |
| FrontmatterPatcherTest.kt | case 10 - a block over the DEFAULT 64 KiB bound is Refused(block_too_large) | `frontmatter_patcher::tests::case_10_a_block_over_the_default_64_kib_bound_is_refused_block_too_large` | ported, same 65,537-byte value |
| FrontmatterPatcherTest.kt | case 9 - the refusal message names the violated rule (§A3 actionable output) | `frontmatter_patcher::tests::case_9_the_refusal_message_names_the_violated_rule_a3_actionable_output` | ported, same input and substring |
| FrontmatterPatcherTest.kt | case 11 - an injected faulty insertion is caught by the post-extraction backstop | `frontmatter_patcher::tests::case_11_an_injected_faulty_insertion_is_caught_by_the_post_extraction_backstop` | ported, same four outputs; Kotlin's `internal postCheckHolds` is `pub fn post_check_holds` |
| FrontmatterPatcherTest.kt | idempotence - patch(patch(x)) inserts exactly once | `frontmatter_patcher::tests::idempotence_patch_patch_x_inserts_exactly_once` | ported |
| FrontmatterPatcherTest.kt | property - every Patched output is a pure single-point insertion satisfying the post-check | `frontmatter_patcher::tests::property_every_patched_output_is_a_pure_single_point_insertion_satisfying_the_post_check` | ported as proptest, 200 cases, no fixed seed (Kotlin sets none). Generators `[ -~]{0,20}` and `[ -~]{0,40}` are Kotest 6.2.5's `Arb.string` default `printableAscii` (U+0020 to U+007E, read from the jar's bytecode); `isLetterOrDigit` is `is_ascii_alphanumeric` on that domain. Kotest's string edge cases are not reproduced |
| FrontmatterPatcherTest.kt | readIdValue reads the column-0 id key's raw value | `frontmatter_patcher::tests::read_id_value_reads_the_column_0_id_keys_raw_value` | ported |
| FrontmatterPatcherTest.kt | readIdValue never honors id:value (a plain scalar no YAML parser reads an id from) | `frontmatter_patcher::tests::read_id_value_never_honors_id_value_a_plain_scalar_no_yaml_parser_reads_an_id_from` | ported |
| FrontmatterPatcherTest.kt | readIdValue is null without a block, without an id key, or with no id line in an invalid-UTF-8 block | `frontmatter_patcher::tests::read_id_value_is_null_without_a_block_without_an_id_key_or_with_no_id_line_in_an_invalid_utf_8_block` | ported |
| FrontmatterPatcherTest.kt | readIdValue reads a clean id line from an otherwise invalid-UTF-8 block (lenient, matching the reader) | `frontmatter_patcher::tests::read_id_value_reads_a_clean_id_line_from_an_otherwise_invalid_utf_8_block_lenient_matching_the_reader` | ported |
| FrontmatterPatcherGoldenTest.kt | `$case: single-point insertion matches the golden bytes`, one per `.out` fixture (12) | `frontmatter_patcher::tests::<case>_single_point_insertion_matches_the_golden_bytes`, 12 tests | ported, one Rust test per fixture under the Kotest-generated name, reading `server/src/test/resources/golden/patcher` in place. Cases: case-mixed-eol, case-no-trailing-newline, case01, case02, case02b, case03, case04, case06, case07, case09aa, case09n, case09v |
| FrontmatterPatcherGoldenTest.kt | `$case: AlreadyPresent (no-op)`, one per `.alreadypresent` fixture (1) | `frontmatter_patcher::tests::case05_already_present_already_present_no_op` | ported, patches twice as Kotlin does |
| FrontmatterPatcherGoldenTest.kt | `$case: Refused($reason)`, one per `.refused` fixture (25) | `frontmatter_patcher::tests::<case>_refused_<reason>`, 25 tests | ported; each test also checks that the `.refused` file names the reason in its test name. Kotlin's `RefusalReason.valueOf` is a test-local name match. Cases: case08 (INVALID_ENCODING), case09a to case09z without 09aa, 09n, 09v (NOT_A_MAPPING) |
| FrontmatterPatcherOracleTest.kt | differential oracle - every Patched block is a real top-level YAML mapping, spliced intact | deferred | its referee is SnakeYAML, a JVM-only YAML parser, and its inputs come from Kotest's seeded RNG (`0xB10C_4A11`), which proptest does not reproduce. Porting its clauses without a YAML parser would weaken it. Substitute evidence, outside the repository: a differential of this port against the compiled Kotlin `FrontmatterPatcher` over 700,000 generated inputs, a quarter of them built from this test's vocabulary verbatim, compared on `patch` bytes, reason, message, `readIdValue` and `postCheckHolds`, with zero mismatches |
| acceptance/ForeverApiGoldenSuite.kt | PB-PATCH-1: the patcher byte-pair corpus (12 accepted + 1 already-present + 25 refused) | deferred | runs the Kotest `FrontmatterPatcherGoldenTest` class through `SelectedSuite` and requires at least 38 tests (:216). The 38 ported golden tests cover that class, and `frontmatter_patcher::tests::the_golden_fixture_directory_holds_exactly_the_ported_cases` pins the count. The suite wrapper belongs to the acceptance harness |
| domain/service/AdoptionPassTest.kt | dry-run lists exactly the unmaterialized pages and the would-refuse pages, and writes nothing | deferred | asserts the PREVIEW report equals the patcher's own accept/refuse split (`patcherOutcomes`, :805) and the refusal message substring. Needs `AdoptionPass`, the harness and `LocalContentStore`, outside this unit |
| domain/service/AdoptionPassTest.kt | materialize: 100% of accepted pages patched (single-insertion byte-diff), second run = zero writes | deferred | asserts each materialized page is the patcher's single-point insertion and the refusal message substring. Needs `AdoptionPass`, the harness and `LocalContentStore`, outside this unit |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids --dry-run lists the unmaterialized and would-refuse pages, prints the caveat, writes nothing | deferred | asserts the printed patcher refusal message at :62. Needs `AdoptCommand` and its adapters. The patcher half, on the same three files, is the extra test `frontmatter_patcher::tests::the_adopt_cli_tree_patches_two_pages_and_refuses_the_quoted_key_one` |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids intent-logs then materializes; a second run reports zero writes | deferred | asserts 2 materialized and 1 refused (the patcher's split) and an `id: ` line in the patched file. Needs `AdoptCommand` and its adapters; the patcher half is the same extra test as above |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | explicit malformed create propose -> 400 invalid_create_content; a no-frontmatter blob is ACCEPTED; an agent-supplied id -> 400 | deferred | the three statuses follow the patcher's Refused, AlreadyPresent and Patched outcomes. Needs `GuardedProposalFacade`, `ProposalService` and the REST harness. The patcher half, on the same three proposed contents, is the extra test `frontmatter_patcher::tests::the_create_proposal_route_inputs_refuse_already_present_and_patch` |
| frameworks/ktor/WriteRouteTest.kt | a BOM file and an invalid-UTF-8 file each round-trip byte-identically (RAW proves fidelity) | deferred | the 200 for the invalid-UTF-8 page follows from `readIdValue` over the submitted bytes and the current page (GuardedMutatingFacade.kt:341-343). The current side is the leniently decoded markdown re-encoded, so a strict decode would read the id there but none from the submitted bytes, and the PUT would be a 422. Needs `GuardedMutatingFacade`, `WritePipeline` and the REST harness |
| frameworks/ktor/WriteRouteTest.kt | a buffer whose frontmatter id differs from (or removes) the path-param id is 422 id_change_unsupported | deferred | the two 422s and the 200 for the lenient-decode trap (:277-288) follow from `readIdValue` over the submitted bytes and the current page (GuardedMutatingFacade.kt:341-343): a strict decode would read no id from the buffer with the invalid byte and turn that 200 into a 422. Needs `GuardedMutatingFacade`, `WritePipeline` and the REST harness |
| frameworks/ktor/WriteRouteTest.kt | a pure-body edit to a non-materialized duplicate page (on-disk id preserved) is 200; changing it is 422 | deferred | the 200 and the 422 follow from `readIdValue` over the submitted bytes and the current page (GuardedMutatingFacade.kt:341-343). Needs `GuardedMutatingFacade`, `WritePipeline`, `IndexBuilder` and the REST harness |
| frameworks/ktor/WriteRouteTest.kt | a byte-identical PUT of a page whose on-disk id is QUOTED is 200, not a false 422 | deferred | the route compares ids through `readIdValue` (comment at :294). Needs `GuardedMutatingFacade`, `WritePipeline` and the REST harness |
| domain/service/IndexCollaboratorAuthorityTest.kt | reader direct surface | not applicable | reflects over `IndexBuilder`'s JVM fields against `EXPECTED_INDEX_BUILDER_FIELDS` (:1224), whose `patcher` entry names `FrontmatterPatcher` (:4435). Checks the Kotlin class shape, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | identity helper direct surface | not applicable | reflects over `IndexIdentityAssignments`' JVM constructor and fields, one of which is `FrontmatterPatcher`. Checks the Kotlin class shape, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | dependency public authority exposure | not applicable | scans `FrontmatterPatcher`'s public JVM API for authority types. The Rust public surface takes only bytes and `PageId` |
| domain/service/ApiTokenServiceTest.kt | mint then authenticate resolves to Agent and stamps last-used to the clock | `api_token_service::tests::mint_then_authenticate_resolves_to_agent_and_stamps_last_used_to_the_clock` | ported with in-test fakes: a token table whose methods mirror `ApiTokens.sq`, a SHA-256 hasher (not constant time), a fixed minter. The real `SqlDelightApiTokenRepository`, `ApiTokenMinter` and `TokenHasher` are not ported. Same inputs and expected values. The SQL active predicate (`revoked_at IS NULL`, exclusive `expires_at > :now`) and the epoch-millis round trip are exercised only once the six ported tests also run against the store's `api_tokens` repository, which belongs with that port |
| domain/service/ApiTokenServiceTest.kt | a wrong secret resolves to Anonymous | `api_token_service::tests::a_wrong_secret_resolves_to_anonymous` | ported with the same fakes. The wrong secret ends in `AA`, so it parses and reaches `verify` |
| domain/service/ApiTokenServiceTest.kt | an unknown but well-formed prefix resolves to Anonymous | `api_token_service::tests::an_unknown_but_well_formed_prefix_resolves_to_anonymous` | ported with the same fakes, same literal |
| domain/service/ApiTokenServiceTest.kt | a revoked token resolves to Anonymous | `api_token_service::tests::a_revoked_token_resolves_to_anonymous` | ported with the same fakes |
| domain/service/ApiTokenServiceTest.kt | an expired token resolves to Anonymous once the clock passes expires_at | `api_token_service::tests::an_expired_token_resolves_to_anonymous_once_the_clock_passes_expires_at` | ported with the same fakes and a `MovableClock` over a shared `Mutex` in place of the Kotlin `MutableClock` |
| domain/service/ApiTokenServiceTest.kt | authenticate routes success through the conditional update: a lost TOCTOU race yields Anonymous | `api_token_service::tests::authenticate_routes_success_through_the_conditional_update_a_lost_toctou_race_yields_anonymous` | ported with a `RaceLosingRepo` decorator over the same fake table |
| domain/service/SecretHygieneTest.kt | mint and authenticate never log the plaintext or the secret segment | deferred | asserts on logback `ListAppender` output. There is no Rust log-capture harness yet, and the test needs the real `ApiTokenMinter`, `TokenHasher` and SQLDelight repository, none ported. The Rust service emits no log record |
| frameworks/ktor/AdminUserCrudTest.kt | an Admin creates a user (with a role + a one-time reset token), lists, disables, and resets | deferred | HTTP round trip through `GuardedAdminFacade` and the Ktor route harness. Neither is ported |
| frameworks/ktor/AdminUserCrudTest.kt | a non-Admin (editor) → 403 on admin user CRUD | deferred | the 403 comes from the route guard over `GuardedAdminFacade`, outside this unit |
| frameworks/ktor/AdminUserCrudTest.kt | creating a user with a taken username → 409 username_exists | deferred | the 409 mapping lives in the route and `GuardedAdminFacade`, outside this unit |
| frameworks/ktor/AdminUserCrudTest.kt | an unknown role is rejected without creating the user | deferred | role parsing is in the route, outside this unit |
| frameworks/ktor/AdminUserCrudTest.kt | disabling or resetting a nonexistent user returns 404 | deferred | the 404 mapping is in the route, outside this unit |
| frameworks/ktor/GuardedAdminFacadeTest.kt | a username UNIQUE-constraint violation on insert maps to UsernameExists (not a 500), even past the preflight | deferred | asserts `CreateUserOutcome.UsernameExists`, the outcome type of this unit, but the subject is `GuardedAdminFacade.createUser`. That class is not ported, and the test uses mockk |
| frameworks/ktor/GuardedAdminFacadeTest.kt | hashes the placeholder password OUTSIDE the create transaction, so the write lock is not held across argon2 | deferred | subject is `GuardedAdminFacade.createUser` and its transaction runner, not ported |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | deferred | subject is `GuardedAdminFacade.disableUser`, which joins a unit of work (D2). Not ported |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | deferred | the rollback is the store's transaction (D2) through `GuardedAdminFacade.disableUser`. Not ported |
| frameworks/ktor/DisableUserAtomicTest.kt | a non-existent userId returns false without opening a transaction | deferred | subject is `GuardedAdminFacade.disableUser`. Not ported |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a valid bearer over loopback resolves to Agent with the bound id | deferred | subject is the Ktor extraction seam (`decidePrincipalExtraction`). Needs Ktor and the real minter, hasher and repository |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a wrong-secret bearer over loopback resolves to Anonymous | deferred | same seam as above |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | no bearer resolves to Anonymous - the gate does not fire | deferred | same seam as above. The `ApiTokenService` call is never reached |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a non-pb bearer resolves to Anonymous, not misparsed | deferred | same seam as above |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a pb bearer over a non-secure transport is refused and the secret is never touched | deferred | the refusal is the HTTP seam's decision, made before `authenticate`. Not ported |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a pb bearer over an allowlisted-proxy-https context is honored | deferred | same seam as above |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | the real Ktor extraction path resolves a minted bearer over loopback | deferred | Ktor and the real minter and repository. Not ported |
| nativeTest/frameworks/ktor/TokenAntiEnumerationTest.kt | unknown-id and wrong-secret are HTTP-indistinguishable and both run the compare once | deferred | Ktor route harness that counts a wrapped hasher. Only the unknown-id half of the `verify` count is covered at unit level, by `api_token_service::tests::verify_runs_exactly_once_for_an_unknown_id`. The wrong-secret count and the HTTP equality are not ported |
| frameworks/ktor/AuthMatrixTest.kt | an Agent bearer resolves through check(): READ_ONLY agent reads (200) but cannot manage (403) | deferred | the 200 needs the real bearer extraction to resolve the minted token to an agent through `authenticate`. Needs `IndexHarness`, the Ktor route harness and `PolicyService`, none ported |
| frameworks/ktor/AuthMatrixTest.kt | a REVOKED Agent bearer is 401 at the route layer: the same token that just read 200 reads 401 after revoke | deferred | the wire form of revoked to `Anonymous` through `authenticate` and `revoke`. Needs `IndexHarness` and the Ktor route harness, not ported. The service-level revoke case is `api_token_service::tests::a_revoked_token_resolves_to_anonymous` |
| frameworks/ktor/DiscussionRoutesTest.kt | revoked and expired bearer credentials refuse before discussion facade | deferred | a revoked bearer and a bearer minted with `Duration.ZERO` (expired at the mint instant, since expiry is exclusive) both get 401. Needs the multi-root REST harness and the discussion facade, not ported. No ported unit test covers the zero TTL |
| nativeTest/frameworks/cli/MintTokenCommandNativeTest.kt | admin mint-token prints a recoverable token whose plaintext is never persisted | deferred | CLI command, stdout capture and the SQLDelight `api_tokens` table. None ported |
| domain/service/SessionServiceTest.kt | mint then authenticate resolves to Human(builtin, userId) | `session_service::tests::mint_then_authenticate_resolves_to_human_builtin_user_id` | ported over the in-test fakes in `setup_service::tests`: the `FakeStore` session table, whose methods mirror `Sessions.sq`, in place of `SqlDelightSessionRepository` on in-memory SQLite; a SHA-256 hasher and a counter minter in place of `TokenHasher` and the CSPRNG `SessionTokenMinter`. Same start instant (epoch millis 1,700,000,000,000), TTLs (7 and 30 days) and clock steps. The SQL predicates and the epoch-millisecond round trip run only once these tests also run against the store's `sessions` repository |
| domain/service/SessionServiceTest.kt | a revoked session authenticates to null | `session_service::tests::a_revoked_session_authenticates_to_null` | ported, same fakes and inputs |
| domain/service/SessionServiceTest.kt | an idle-expired session authenticates to null | `session_service::tests::an_idle_expired_session_authenticates_to_null` | ported, same fakes, clock at t0 plus 8 days |
| domain/service/SessionServiceTest.kt | an absolute-expired session authenticates to null even when kept active | `session_service::tests::an_absolute_expired_session_authenticates_to_null_even_when_kept_active` | ported, same 40 daily authenticates, then t0 plus 31 days |
| domain/service/SessionServiceTest.kt | the DB stores the SHA-256 hash, never the plaintext cookie | `session_service::tests::the_db_stores_the_sha_256_hash_never_the_plaintext_cookie` | ported; the plaintext's UTF-8 bytes (Kotlin `encodeToByteArray`) find no row |
| domain/service/ConcurrentRevokeSessionTest.kt | authenticate routes success through the conditional UPDATE: a lost race yields null | `session_service::tests::authenticate_routes_success_through_the_conditional_update_a_lost_race_yields_null` | ported with a `RaceLosingRepo` decorator over the fake session table |
| domain/service/ConcurrentRevokeSessionTest.kt | a real revoke/authenticate race never grants after the revoke commits | `session_service::tests::a_real_revoke_authenticate_race_never_grants_after_the_revoke_commits` | ported, two real threads and 200 authenticates. The fake's writer lock serializes the revoke and the conditional touch, as SQLite's write lock does; the linearization of the real SQL is the store's to prove |
| domain/service/LoginServiceTest.kt | correct credentials → Success with a minted session (re-read inside the txn still enabled) | `login_service::tests::correct_credentials_success_with_a_minted_session_re_read_inside_the_txn_still_enabled` | ported. The MockK `UserRepository` becomes a `FakeStore` holding the same row; the MockK `PasswordHasher` becomes `ScriptedHasher` (true only for `$argon2id$real`, every call logged); the MockK `SessionService` becomes the real service over the store, since `SessionService` is a concrete struct, so `verify(exactly = 1) { create("u1") }` is the committed session rows equal to `["u1"]` |
| domain/service/LoginServiceTest.kt | disabled between the verify and the txn re-read → Disabled, no session (B2a) | `login_service::tests::disabled_between_the_verify_and_the_txn_re_read_disabled_no_session_b2a` | ported. The held repository answers `find_by_username`; the `Injecting` runner replaces the scope's `users().find_by_id` with the MockK answer for `u1` (D2 section 2). Also asserts the early outcome commits (decision log `[true]`) |
| domain/service/LoginServiceTest.kt | user vanished between the verify and the txn re-read → InvalidCredentials, no session (no existence leak) | `login_service::tests::user_vanished_between_the_verify_and_the_txn_re_read_invalid_credentials_no_session_no_existence_leak` | ported as the row above, with the re-read answering `None` |
| domain/service/LoginServiceTest.kt | wrong password → InvalidCredentials, no session | `login_service::tests::wrong_password_invalid_credentials_no_session` | ported. MockK's strict repository had no `findById` answer, so the Kotlin test also proves no re-read ran; here that is `begins == 0` |
| domain/service/LoginServiceTest.kt | a disabled user → Disabled, and the dummy hash is still verified (timing parity) | `login_service::tests::a_disabled_user_disabled_and_the_dummy_hash_is_still_verified_timing_parity` | ported; `verify(exactly = 1)` on the dummy is the verify log equal to `[dummy]`, plus `begins == 0` |
| domain/service/LoginServiceTest.kt | an unknown user → InvalidCredentials, and the dummy hash is verified exactly once (anti-enumeration) | `login_service::tests::an_unknown_user_invalid_credentials_and_the_dummy_hash_is_verified_exactly_once_anti_enumeration` | ported, same as the row above over an empty store |
| domain/service/SetupServiceTest.kt | bootstrap creates a user + a builtin ADMIN grant and marks the token used | `setup_service::tests::bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used` | ported over `FakeStore` (its four tables mirror `Users.sq`, `SubjectRole.sq`, `SetupTokens.sq`, `Sessions.sq`) in place of in-memory SQLite, `FakeArgon2` in place of `Argon2PasswordHasher(memoryKb = 256, iterations = 1)`, and the real `UuidV7IdProvider`. Same assertions; like Kotlin, none reads `used_at` |
| domain/service/SetupServiceTest.kt | a second consume of the same token fails: single-use | `setup_service::tests::a_second_consume_of_the_same_token_fails_single_use` | ported |
| domain/service/SetupServiceTest.kt | a bootstrap consume with an already-taken username → UsernameExists (409), NOT a 500, and the token is not burned | `setup_service::tests::a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned` | ported. A body works on a copy of the store that replaces it only on commit, so the rollback is real; seen red when the fake commits every body, and when the duplicate is mapped to `Ok` inside the body. Also asserts the decision log `[true, false, true]` |
| domain/service/SetupServiceTest.kt | consumeBootstrap REJECTS a RESET token: no cross-purpose privilege escalation to a new ADMIN | `setup_service::tests::consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin` | ported |
| domain/service/SetupServiceTest.kt | consumeReset REJECTS a BOOTSTRAP token: purpose-bound symmetry can't regress | `setup_service::tests::consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress` | ported |
| domain/service/SetupServiceTest.kt | the argon2 hash is NOT run for a bogus/cross-purpose token, but IS for a valid one (fix E) | `setup_service::tests::the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e` | ported; `FakeArgon2` counts hashes, as `CountingPasswordHasher` does |
| domain/service/SetupServiceTest.kt | a concurrent double-consume of one token admits exactly one (atomic markUsed + txn) | `setup_service::tests::a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn` | ported, two real threads. The fake runs one transaction at a time, as `BEGIN IMMEDIATE` does, and refuses a bare call only on the thread holding the transaction, as the store will |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword revokes ALL of the user's sessions; a wrong current password leaves them intact | `setup_service::tests::change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact` | ported over the same fakes |
| domain/service/RevokeAllOnPasswordChangeTest.kt | consumeReset revokes ALL of the user's sessions | `setup_service::tests::consume_reset_revokes_all_of_the_users_sessions` | ported |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword rolls BOTH writes back when revoke fails: the old hash + the old sessions survive (B2b) | `setup_service::tests::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b` | ported. Kotlin gives the failing `SetupService` a `SessionService` over a throwing repository; under the unit of work the joined revoke reaches only the scope, so `Injecting` fails the scope's `sessions().revoke_all_for_user` (D2 section 2). `shouldThrow<RuntimeException>` is the `Err` with the injected message. Seen red when the fake commits every body. Also asserts the decision log `[true, false]` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a user deleted between the verify and the txn body → UserNotFound, no rows mutated (B2b) | `setup_service::tests::a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b` | ported. One call counter spans both reads: the held `HeldUsers` answers the first, the `Injecting` scope the second, each returning the row only on call 1, as Kotlin's `takeIf { calls == 1 }` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a concurrent password change committed before the txn body → WrongCurrentPassword, the newer hash survives (B2b drift) | `setup_service::tests::a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift` | ported. The racing reset runs inside the held repository's first `find_by_id`, after its read, as Kotlin's `also` block does. Also asserts the drift outcome commits (decision log `[true, true, true]`) |
| domain/service/LoginRaceDisableTest.kt | a disable+revoke committed during the verify window leaves NO valid session for the user | `login_service::tests::a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user` | ported with `std::thread::scope` and two `Barrier`s in place of the `CountDownLatch`es; only the first `verify` parks, as the latches let later calls through. The adversary is `in_transaction` over the store with `set_disabled` and `revoke_all_for_user_in` through the scope. Seen red with the in-transaction disabled check removed |
| domain/service/LoginRaceDisableTest.kt | a password change+revoke committed during the verify window leaves NO valid session for the user | `login_service::tests::a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user` | ported as the row above; the adversary is `change_password` over a separate fixture with its own hasher. Seen red with the in-transaction hash-drift guard removed |
| domain/service/AuthSecretHygieneTest.kt | mint + consume + login never log the setup token or the session cookie plaintext | deferred | asserts on logback `ListAppender` output, and there is no Rust log-capture harness yet. The three Rust services emit no log record |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `LoginService.kt`, `SessionService.kt` and `SetupService.kt` (:4421, :4424). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `LoginService`, `LoginOutcome` and its three subtypes, `SessionService` with `Authenticated` and `Companion`, `SetupService` with `Companion`, and the `BootstrapOutcome`, `ChangeOutcome` and `ResetOutcome` hierarchies (:4568-4570, :4616-4622). Checks the Kotlin source tree, not behavior |
| frameworks/ktor/SessionFlowTest.kt | login mints a FRESH session; an inbound attacker cookie does not survive (fixation) | deferred | asserts the rotated cookie from `LoginService` and `SessionService.create` through the login route. Needs the Ktor route harness, not ported |
| frameworks/ktor/SessionFlowTest.kt | logout revokes the session; the next request is anonymous | deferred | asserts `SessionService.revoke` then `authenticate` through the logout route and the cookie seam. Needs the route harness |
| frameworks/ktor/SessionFlowTest.kt | a password change revokes the session (force re-login) | deferred | asserts `change_password`'s revoke-all through the password route. Needs the route harness |
| frameworks/ktor/SetupTokenTest.kt | consuming a bootstrap token creates the first admin and logs them in | deferred | asserts the 201 (`BootstrapOutcome::Created`) and the session `create` that follows it in the route. Needs the route harness |
| frameworks/ktor/SetupTokenTest.kt | a second consume of the same token fails: single-use | deferred | asserts `setup_token_invalid`, the route's mapping of `TokenInvalid`. The service half is `setup_service::tests::a_second_consume_of_the_same_token_fails_single_use` |
| frameworks/ktor/LoginFlowTest.kt | login preserves $label with the valid chosen form credentials (six labels) | deferred | asserts a 200, one verify, one session row and an authenticated session, the `Success` path. Needs the route harness |
| frameworks/ktor/LoginFlowTest.kt | correct credentials set a pb_session cookie + return a CSRF token; the next request is the human session | deferred | asserts the minted cookie and CSRF token from `LoginOutcome::Success`. Needs the route harness |
| frameworks/ktor/LoginFlowTest.kt | a wrong password → 401 invalid_credentials with no cookie | deferred | the 401 is the route's mapping of `InvalidCredentials`. The service half is `login_service::tests::wrong_password_invalid_credentials_no_session` |
| frameworks/ktor/LoginFlowTest.kt | a disabled user → the SAME 401 invalid_credentials (not an oracle) | deferred | the 401 is the route's mapping of `Disabled`. The service half is `login_service::tests::a_disabled_user_disabled_and_the_dummy_hash_is_still_verified_timing_parity` |
| frameworks/ktor/SetupMediaAdmissionTest.kt | $message refuses $label without using the token or changing credentials (11 labels on each of the two paths) | deferred | after the 415, asserts `LoginService.login` outcomes, `SessionService.authenticate` on a pre-reset session, the 201 or 204 consume, the reset's revoke-all, and the replay's `setup_token_invalid`. Needs the raw CIO server and the route harness |
| frameworks/ktor/BodyCredentialGateTest.kt | login over loopback passes the secure-context gate and reaches the service (401, not 421) | deferred | the 401 is `InvalidCredentials` through the route. Needs the route harness |
| frameworks/ktor/BodyCredentialGateTest.kt | setup/consume over loopback passes the gate and reaches the service (token_invalid, not 421) | deferred | the code is `TokenInvalid` from `consume_bootstrap` through the route. Needs the route harness |
| frameworks/ktor/BodyCredentialGateTest.kt | reset/consume over loopback passes the gate and reaches the service (token_invalid, not 421) | deferred | the code is `TokenInvalid` from `consume_reset` through the route. Needs the route harness |
| frameworks/ktor/PublicAllowlistLetsLoginThroughTest.kt | anonymous login reaches the handler under enforced mode (its own 401-bad-creds, not the authZ unauthorized) | deferred | the 401 `invalid_credentials` is `InvalidCredentials` through the route. Needs the route harness and the policy |
| frameworks/ktor/PublicAllowlistLetsLoginThroughTest.kt | anonymous setup/consume reaches the handler (bad token → setup_token_invalid), not the authZ unauthorized | deferred | the code is `TokenInvalid` through the route. Needs the route harness and the policy |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | deferred | besides the facade row above, asserts `SessionService.authenticate` after `revoke_all_for_user_in` joined the disable transaction. Needs `GuardedAdminFacade` |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | deferred | besides the facade row above, asserts `authenticate` still grants after the rolled-back revoke. Needs `GuardedAdminFacade`. The same rollback shape for `change_password` is ported as `setup_service::tests::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b` |
| frameworks/ktor/AdminUserCrudTest.kt | an Admin creates a user (with a role + a one-time reset token), lists, disables, and resets | deferred | besides the facade row above, the created user's `reset_token` and the reset's 200 come from `mint_reset_token`. Needs `GuardedAdminFacade` and the route harness |
| frameworks/ktor/AdminUserCrudTest.kt | disabling or resetting a nonexistent user returns 404 | deferred | besides the facade row above, the reset 404 is `mint_reset_token` returning `None`. Needs `GuardedAdminFacade` and the route harness |
| frameworks/cli/SetupTokenCommandTest.kt | setup-token mints on an empty builtin DB and the printed token consumes successfully | deferred | asserts `consume_bootstrap` returns `Created` for the token `mint_bootstrap_token` minted through `AdminCommand`. Needs the CLI and the store |
| frameworks/cli/LocalProvisionTransactionTest.kt | empty-state baseline comes from disk and explicit builtin tokens retain independent single-use behavior | deferred | asserts `Created`, then `TokenInvalid` on replay, for CLI-minted tokens (:523-528). Needs `LocalProvisionTransaction`, `AdminCommand` and the store |
| frameworks/cli/LocalProvisionTransactionTest.kt | expired explicit builtin token refuses and throwing anonymous output is a checked committed failure | deferred | asserts `TokenInvalid` for a token whose `expires_at` was set to 0 (:920-923), the pre-check's expiry clause. Needs `LocalProvisionTransaction`, `AdminCommand` and the store |
| nativeTest/frameworks/ktor/SessionLoginNativeTest.kt | login over the real module sets a session cookie and the next request is the human session | deferred | the `Success` path and the cookie seam's `authenticate` through the real module. Needs the route harness. The Rust tests are already native code |
| nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt | native setup and reset reject plain media then consume the same token as JSON | deferred | asserts `Created`, `LoginOutcome::Success`, `mint_reset_token`, the reset's revoke-all on a live session and the new password (:47-75). Needs the route harness |
| nativeTest/frameworks/ktor/AuthDtoContentNegotiationNativeTest.kt | native login accepts JSON charset without Origin with the same valid credentials | deferred | the `Success` path through the real module. Needs the route harness |
| OfflineLaunchConfigCliSmokeTest.kt | compiled CLI retains builtin HTTP auth across reviewed launch and root transitions | deferred | a shell smoke over the compiled CLI: setup consume, an authenticated session and a single-use replay refusal (:89-95). Needs the built binary; a conformance-harness case |
| domain/service/AgentDirectCommitDecisionTest.kt | a plain multi-segment glob matches the exact path only | `agent_direct_commit_decision::tests::a_plain_multi_segment_glob_matches_the_exact_path_only` | ported, same globs and paths |
| domain/service/AgentDirectCommitDecisionTest.kt | `*` matches within ONE segment and NEVER crosses `/` | `agent_direct_commit_decision::tests::matches_within_one_segment_and_never_crosses` | ported |
| domain/service/AgentDirectCommitDecisionTest.kt | `?` matches exactly one non-`/` char | `agent_direct_commit_decision::tests::matches_exactly_one_non_char` | ported |
| domain/service/AgentDirectCommitDecisionTest.kt | `**` matches ZERO OR MORE whole segments - both directions | `agent_direct_commit_decision::tests::matches_zero_or_more_whole_segments_both_directions` | ported. The Kotlin name has an em dash where this row has a hyphen |
| domain/service/AgentDirectCommitDecisionTest.kt | `**/foo.md` matches foo.md at root AND nested | `agent_direct_commit_decision::tests::foo_md_matches_foo_md_at_root_and_nested` | ported |
| domain/service/AgentDirectCommitDecisionTest.kt | a `**` in the middle absorbs zero-or-more segments | `agent_direct_commit_decision::tests::a_in_the_middle_absorbs_zero_or_more_segments` | ported |
| domain/service/AgentDirectCommitDecisionTest.kt | matching is CASE-SENSITIVE -> a case mismatch degrades | `agent_direct_commit_decision::tests::matching_is_case_sensitive_a_case_mismatch_degrades` | ported |
| domain/service/AgentDirectCommitDecisionTest.kt | a leading `/` is stripped at parse (equivalent to the slash-free glob) | `agent_direct_commit_decision::tests::a_leading_is_stripped_at_parse_equivalent_to_the_slash_free_glob` | ported |
| domain/service/AgentDirectCommitDecisionTest.kt | a single trailing `/` drops the empty trailing segment | `agent_direct_commit_decision::tests::a_single_trailing_drops_the_empty_trailing_segment` | ported |
| domain/service/AgentDirectCommitDecisionTest.kt | an NFD-form glob is NFC-normalized at parse so it matches the always-NFC TreePath | `agent_direct_commit_decision::tests::an_nfd_form_glob_is_nfc_normalized_at_parse_so_it_matches_the_always_nfc_tree_path` | ported, same escaped NFD and NFC literals |
| domain/service/AgentDirectCommitDecisionTest.kt | a blank, empty, `..`, `.`, or empty-interior-segment glob is rejected naming the pattern | `agent_direct_commit_decision::tests::a_blank_empty_or_empty_interior_segment_glob_is_rejected_naming_the_pattern` | ported; `shouldContain` stays a substring check on the error's `Display`, which is the Kotlin message |
| domain/service/AgentDirectCommitDecisionTest.kt | agentWriteDecision: COMMIT in-glob -> DirectCommit; everything else -> DegradeToProposal | `agent_direct_commit_decision::tests::agent_write_decision_commit_in_glob_direct_commit_everything_else_degrade_to_proposal` | ported; `shouldBeInstanceOf` is `matches!` on the variant |
| domain/service/AgentDirectCommitDecisionTest.kt | no-divergence: the decision's targetPath is the SAME object passed in (reference identity, WI-3) | `agent_direct_commit_decision::tests::no_divergence_the_decisions_target_path_is_the_same_object_passed_in_reference_identity_wi_3` | ported; `===` is `std::ptr::eq`, which holds because both variants borrow the caller's `TreePath` |
| frameworks/config/DirectCommitGlobConfigTest.kt | a colon is a LITERAL in the pattern grammar - a glob is never split on anything but the path separator | `agent_direct_commit_decision::tests::a_colon_is_a_literal_in_the_pattern_grammar_a_glob_is_never_split_on_anything_but_the_path_separator` | ported; its subject is `CommitGlob.parse` and `matches` alone |
| frameworks/config/DirectCommitGlobConfigTest.kt | the RETARGET pin: a colon-bearing MAIN glob stays a MAIN glob even once a root of that name exists | deferred | asserts the `root` and `matches` of the globs `ConfigValuePolicy.agentDirectCommitGlobs` builds from a loaded HOCON file. Needs `ConfigLoader` and `ConfigValuePolicy`, not ported. The matcher half is the colon-literal test above |
| frameworks/config/DirectCommitGlobConfigTest.kt | a PRE-C4 config (globs list only, no block) loads to the identical CommitGlob set, every entry rooted at main | deferred | asserts `root` and `matches` on globs built by the config loader. Needs `ConfigLoader` and `ConfigValuePolicy` |
| frameworks/config/DirectCommitGlobConfigTest.kt | the per-root BLOCK is the ONLY way to grant an extra root, and it is opt-in | deferred | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | roots.docs alone is a complete primary grant source rather than an empty legacy fallback | deferred | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | the env var still overrides the primary root's file list and leaves an EXTRAS-only block intact (the LEGAL combination) | deferred | same as above, plus the environment override |
| frameworks/config/DirectCommitGlobConfigTest.kt | the SAME config WITHOUT roots.docs loads, with the env var as the primary root's list (the refusal is about the conflict) | deferred | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | `globs` + `roots.docs` together REFUSE at boot, naming BOTH keys - never a union, never a silent winner | not applicable | the refusal and its message come from `ConfigDecoder.mainDirectCommitGlobs` before any pattern is parsed |
| frameworks/config/DirectCommitGlobConfigTest.kt | the ENV VAR + `roots.docs` together ALSO refuse - the env var is a THIRD spelling of the same one key | not applicable | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | an UNKNOWN root key in the block refuses at boot, naming the key | not applicable | the refusal is `ConfigDecoder.buildDirectCommitGlobsByRoot`'s, not `CommitGlob`'s |
| frameworks/config/DirectCommitGlobConfigTest.kt | an ILLEGAL-SLUG block key refuses with the parseRoot message | not applicable | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | a direct-commit glob on a NON-editable root WARNS - the editable gate denies first, so it can grant nothing | not applicable | the warning is `ConfigBootInspector`'s |
| frameworks/config/DirectCommitGlobConfigTest.kt | the same warning covers a non-editable MAIN - whose globs live in their OWN key, not the by-root block | not applicable | same as above |
| frameworks/config/PlainbaseConfigTest.kt | a malformed PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS entry fails fast at load naming the bad pattern | deferred | the message is `CommitGlob.parse`'s, raised through `ConfigDecoder.requireParseableGlobs`. Needs `ConfigLoader`. The parse half (a `..` pattern is named in the message) is `agent_direct_commit_decision::tests::a_blank_empty_or_empty_interior_segment_glob_is_rejected_naming_the_pattern` |
| frameworks/config/PlainbaseConfigTest.kt | auth mode precedes CIDRs, which precede main direct-commit globs | deferred | its third assertion is the exact `CommitGlob.parse` message `agentDirectCommit glob must not contain a '.' or '..' segment: 'bad/../glob'`, raised through `ConfigDecoder.requireParseableGlobs` once the mode and CIDRs are valid. Needs `ConfigLoader`; the ordering is the loader's. The message format is the `DotSegment` variant's, pinned exactly by `agent_direct_commit_decision::tests::parse_rejections_carry_the_kotlin_messages` (on `./`) |
| frameworks/config/PlainbaseConfigTest.kt | valid agentDirectCommit.globs survive load and parse to CommitGlobs via the accessor | deferred | asserts `matches` on a glob built by `ConfigValuePolicy`. Needs `ConfigLoader` and `ConfigValuePolicy` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | MASTER: a COMMIT agent's identical PUT is a 200 direct commit IN-glob and a 202 degrade OUT-of-glob | deferred | the 200 and the 202 follow from `agentWriteDecision` (GuardedMutatingFacade.kt:201). Needs `GuardedMutatingFacade`, `WritePipeline`, `ProposalService` and the REST harness. The decision half is `agent_direct_commit_decision::tests::agent_write_decision_commit_in_glob_direct_commit_everything_else_degrade_to_proposal`. The unified-diff row for this test is above |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | mode gate first: a PROPOSE agent on an IN-glob path STILL degrades (the glob is a COMMIT capability) | deferred | same harness as MASTER; the decision half is the same truth-table test |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | READ_ONLY agent → 403 + a DENIED EDIT@"proposal" audit row; no proposal, disk unchanged | deferred | the decision degrades, then the proposal's policy check denies. Needs the facade, `PolicyService` and the REST harness |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | default [] globs: EVERY agent write - even a COMMIT - degrades (202); disk unchanged | deferred | same harness as MASTER; the empty-globs arm is in the truth-table test. The Kotlin name has em dashes where this row has hyphens |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | revoked COMMIT token in-glob: agentModeFor → null fail-safe DEGRADES, the propose-gate then denies → 403 | not applicable | a null mode makes the facade build the degrade itself (GuardedMutatingFacade.kt:198-199) without calling `agentWriteDecision` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | a Human EDITOR PUT is still a 200 direct write (a Human is NEVER glob-checked) | not applicable | a Human never reaches the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a PROPOSE agent POST /pages DEGRADES to a create-proposal (202); NO page created; an allowed CREATE@"proposal" audit | deferred | the 202 follows from `agentWriteDecision` on the create path (GuardedMutatingFacade.kt:423). Needs the facade, `ProposalService` and the REST harness |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a COMMIT agent OUT-of-glob POST /pages DEGRADES (202); NO page created; a PENDING create-proposal | deferred | same as above |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a COMMIT agent IN-glob (docs/**) POST /pages is a 201 direct create | deferred | same as above |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a COMMIT agent under the DEFAULT empty globs DEGRADES (202); NO page created | deferred | same as above |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a READ_ONLY agent POST /pages is 403 (the degrade's inner checkCreate denies); NO page, NO proposal | deferred | the decision degrades, then the create proposal's policy check denies. Needs the facade, `PolicyService` and the REST harness |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a Human EDITOR POST /pages is STILL a 201 (a Human is NEVER glob-checked) | not applicable | a Human never reaches the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | git-attribution: an in-glob COMMIT agent's direct commit is git-attributed to the AGENT (author == committer), not 'Plainbase' | not applicable | the glob only routes the write to the direct path; the assertion is the git identity the facade passes |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | missing-page COMMIT → 404 page_not_found DIRECT (not a StaleBase degrade); no proposal; an EDIT@id audit row | not applicable | an unknown id takes the `IdResolution.None` arm (GuardedMutatingFacade.kt:174-177), which answers before the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | tombstoned-id COMMIT → the frozen 409 page_deleted, never 404: ONE write vocabulary regardless of principal | not applicable | the 409 comes from `goneOrNotFound`, which both arms that reach it (GuardedMutatingFacade.kt:174-177, :179-191) call before the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | PUT-path stale_base 400: a COMMIT agent out-of-glob whose base_hash no longer matches disk → 400 stale_base; no proposal | deferred | the decision degrades the out-of-glob write, then `ProposalService` refuses the stale base. Needs the facade, `ProposalService` and the REST harness |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | 6a - ADMIN-Human approving an OUT-of-glob proposal applies cleanly (the apply is never glob-checked) | not applicable | the apply never reaches the decision. The Kotlin name has an em dash where this row has a hyphen |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | 6b - an off-mode AGENT approver direct-applies an OUT-of-glob proposal: page updates, APPLIED, no phantom, no 500 | not applicable | same as above |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-degrade: an out-of-glob COMMIT agent POST /pages is a 202 + proposal_id (NOT 403); a PENDING create-proposal exists | deferred | the 202 follows from `agentWriteDecision` degrading the out-of-glob create (GuardedMutatingFacade.kt:423). Needs the facade, `ProposalService` and the REST harness. The decision half is `agent_direct_commit_decision::tests::agent_write_decision_commit_in_glob_direct_commit_everything_else_degrade_to_proposal` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-degrade: a READ_ONLY agent POST /pages is 403 (the degrade's inner checkCreate denies); NO proposal stored | deferred | the decision degrades, then the create proposal's policy check denies. Needs the facade, `PolicyService` and the REST harness |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | approved OUT-of-glob create LANDS (the PROPOSAL_APPLY bypass); + an off-mode AGENT approver still lands (keys on WriteOrigin, not principal) | deferred | its `as CreateOutcome.DegradedToProposal` casts need `agentWriteDecision` to degrade a COMMIT agent's out-of-glob create and a PROPOSE agent's create; the asserted subject is the apply. Needs the facade, `ProposalService` and the create-apply harness |
| frameworks/ktor/CreateApplyDifferentialTest.kt | `a ${type ?: "legacy"} direct POST-create and degrade->approve create produce byte-identical on-disk bytes`, for `legacy` and `Reference` (2) | deferred | flow B asserts the 202 of an out-of-glob COMMIT agent's POST /pages (:98), the degrade `agentWriteDecision` chooses; the asserted subject is byte identity across the two flows. Needs the facade, `ProposalService`, `LocalContentStore` and the REST harness |
| frameworks/ktor/RootPolicyAuthzMatrixTest.kt | 7. a COMMIT agent: the PRIMARY's glob does NOT authorize an extra root; the same pattern under the extra's key DOES | deferred | the 202 and the 200 follow from the root filter in `agentWriteDecision`. Needs the multi-root REST harness and the facade. The decision half, on the same pattern, root and path, is `agent_direct_commit_decision::tests::a_glob_authorizes_only_the_root_whose_key_declared_it` |
| nativeTest/frameworks/ktor/AgentDirectCommitNativeTest.kt | an in-glob agent COMMIT direct-commits natively | deferred | asserts the 200 of an in-glob COMMIT PUT under the image. Needs the native REST wiring and Ktor. The Rust decision is native code under `cargo test` already |
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `AgentDirectCommitDecision.kt` (:4410) and `DiscussionSyncState.kt` (:4416). Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `AgentWriteDecision`, its two subtypes, `CommitGlob` and its companion (:4499-4501), and `RootSync`, its two subtypes and `DiscussionSyncState` (:4536-4537). Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service non-class declaration inventory | not applicable | `EXPECTED_SERVICE_NON_CLASS_DECLARATIONS` also names `fun agentWriteDecision` (:4463). Checks the Kotlin source tree, not behavior |
| domain/service/DiscussionUnsyncedTest.kt | an unsynced page discussion count is refused before reading marker files | deferred | asserts `isUnsynced` stays true after `SyncedDiscussionIndex.pageDiscussionCount` refuses. Needs `SyncedDiscussionIndex`, `JdbcDiscussionRows` and `LocalDiscussionStore`, not ported |
| domain/service/DiscussionUnsyncedTest.kt | a direct publish of a failed read throws without publish failed | deferred | asserts `isUnsynced` is false after a failed `publish`. Needs `SyncedDiscussionIndex` and the discussion DB |
| domain/service/DiscussionUnsyncedTest.kt | a page count database failure enters unsynced and surfaces as a discussion read failure | deferred | asserts `isUnsynced` turns true. Needs `SyncedDiscussionIndex`, the discussion DB and `DbFaults` |
| domain/service/DiscussionUnsyncedTest.kt | a non scope root is refused by the discussion index | deferred | asserts the message `not a discussion root: archive`, which is `DiscussionSyncState`'s, raised through `SyncedDiscussionIndex.publish`, and that no row was written. Needs `SyncedDiscussionIndex` and the discussion DB. The message half is `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call` |
| domain/service/DiscussionUnsyncedTest.kt | an unreadable database serves facts and lists from the files | deferred | asserts `isUnsynced` turns true. Needs `DiscussionReads`, the discussion DB and `DbFaults` |
| domain/service/DiscussionUnsyncedTest.kt | a comment write failure during running recovery keeps the root unsynced | deferred | asserts `isUnsynced` across a recovery. Needs `DiscussionReparseExecutor` and `DiscussionWorld` |
| domain/service/DiscussionUnsyncedTest.kt | enters during a pending timer start one recovery | deferred | two `enter` calls run the attached callback twice and the executor schedules once; asserts `isUnsynced` is false after recovery. Needs `DiscussionReparseExecutor` and `DiscussionWorld`. The callback-on-every-enter half is `discussion_sync_state::tests::enter_runs_the_callback_after_publishing_and_outside_every_lock` |
| domain/service/DiscussionUnsyncedTest.kt | a successful apply resets the recovery backoff | deferred | asserts `isUnsynced` stays true. Needs `DiscussionReparseExecutor` and `DiscussionWorld` |
| domain/service/DiscussionWriterTest.kt | a post-write publish failure turns the root unsynced once | deferred | asserts `current` is `Unsynced` at generation 1. Needs `DiscussionWriter`, `SyncedDiscussionIndex` and `DbFaults` |
| domain/service/DiscussionWriterTest.kt | an interrupted post-write publish keeps the committed result and interrupt flag | deferred | asserts `current` is `Unsynced` at generation 1. Needs `DiscussionWriter` and thread interruption, which Rust does not have |
| domain/service/AnchorPrecomputeTest.kt | cancelled marker permit clears running work without scheduling a retry | deferred | asserts `isUnsynced` is false. Needs `AnchorPrecompute` |
| domain/service/AnchorPrecomputeTest.kt | a discussions db match cache write unsyncs its root | deferred | asserts `isUnsynced` turns true. Needs `AnchorPrecompute` and `DbFaults` |
| domain/service/AnchorPrecomputeTest.kt | a page deferred by an unsynced root is retried after recovery | deferred | asserts `clearIf` of the current `Unsynced` generation returns true. Needs `AnchorPrecompute`. The `clearIf` half is `discussion_sync_state::tests::clear_if_clears_only_the_unsynced_generation_it_names` |
| domain/service/AnchorPrecomputeTest.kt | recovery uses the current page snapshot after an unsynced full pass | deferred | same `clearIf` assertion as above. Needs `AnchorPrecompute` and `IndexBuilder` |
| domain/service/AnchorPrecomputeTest.kt | publication and reindex exclude disabled scope even with seeded derived rows | deferred | asserts `scopeRoots` of `DiscussionSyncState(emptyList())` is empty, then `AnchorPrecompute` behavior. Needs `AnchorPrecompute`. The empty-scope half is in `discussion_sync_state::tests::every_scope_root_starts_synced_at_generation_zero_in_the_given_order` |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache read failure enters unsynced and still serves the file backed match | deferred | asserts `isUnsynced` turns true. Needs `AnchorMatches` and `DbFaults` |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache store failure still serves the computed match | deferred | same as above |
| domain/service/DiscussionAnchorMatchesTest.kt | a non scope root is refused by the anchor matcher | deferred | asserts the message `not a discussion root: archive`, which is `DiscussionSyncState`'s, raised by the `current` call at AnchorMatches.kt:46 before any page read. Needs `AnchorMatches` and its anchor world, not ported. The message half is `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call` |
| domain/service/DiscussionPageResolverTest.kt | a non scope root is refused | deferred | asserts the message `not a discussion root: archive`, which is `DiscussionSyncState`'s, raised by the `current` call at DiscussionPageResolver.kt:28. Needs `DiscussionPageResolver`, `RootAvailability` and `AbsenceClassifier`, not ported. The message half is `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call` |
| frameworks/discussion/DiscussionReadsTest.kt | projection callback failures do not mark a synced root unsynced or retry file reads | deferred | asserts `isUnsynced` stays false. Needs `DiscussionReads` and `DiscussionWorld` |
| frameworks/discussion/DiscussionReadsTest.kt | a rows query failure still enters file fallback | deferred | asserts `isUnsynced` turns true. Needs `DiscussionReads` and `DiscussionWorld` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | one unreadable discussion is isolated as failed | deferred | asserts `current` is `Synced(0)`. Needs `DiscussionReparseExecutor` and `DiscussionWorld` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | strict recovery re-reads every id and never trusts stamps | deferred | asserts `isUnsynced` is false after recovery. Needs `DiscussionReparseExecutor` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a discussions entry insert failure keeps recovery unsynced | deferred | asserts `isUnsynced` stays true. Needs `DiscussionReparseExecutor` and `DbFaults` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a root lost during a re-parse changes no row | deferred | asserts `isUnsynced` turns true. Needs `DiscussionReparseExecutor` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a symlinked collection enters cause symlink at runtime | deferred | asserts the `Unsynced` cause is `symlink`. Needs `DiscussionReparseExecutor` and `LocalDiscussionStore` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a recovery timer that fires during scheduling is re-posted | deferred | asserts `isUnsynced` before and after recovery. Needs `DiscussionReparseExecutor` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed recovery retries with backoff then clears | deferred | asserts `isUnsynced` is false at the end. Needs `DiscussionReparseExecutor` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | an enter after a successful clear is never lost | deferred | asserts `isUnsynced` true, then false. Needs `DiscussionReparseExecutor` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | after recovery clears then becomes unsynced, the next delay is the base delay | deferred | asserts `isUnsynced` turns true. Needs `DiscussionReparseExecutor` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | afterClear is skipped when a newer generation prevents clear | deferred | asserts `isUnsynced` stays true when `clearIf` meets a newer generation. Needs `DiscussionReparseExecutor`. The stale-generation half is `discussion_sync_state::tests::clear_if_clears_only_the_unsynced_generation_it_names` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a run that finds the root already synced resets the backoff | deferred | asserts `enter` then `clearIf(ROOT, 1)` is true and `current` is `Synced(1)`, then the executor's backoff. Needs `DiscussionReparseExecutor`. The sync-state half, on the same calls and values, is `discussion_sync_state::tests::clear_if_clears_only_the_unsynced_generation_it_names` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a sticky unavailable root is not polled | deferred | asserts `isUnsynced` stays true. Needs `DiscussionReparseExecutor` and `RootAvailability` wiring |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted JDBC reader acquisition stops indexed queries before file fallback | deferred | asserts `isUnsynced` stays false. Needs `DiscussionReads` and thread interruption |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted anchor marker permit stops before cache work | deferred | same as above, through `AnchorPrecompute` |
| frameworks/discussion/DiscussionBootTest.kt | a boot step failure unsyncs only that root | deferred | asserts one root's `Unsynced` cause and the other's `Synced(0)`. Needs `DiscussionBoot` |
| frameworks/discussion/DiscussionBootTest.kt | an interrupted reparse stops boot without marking the root unsynced | deferred | asserts `current` is `Synced(0)`. Needs `DiscussionBoot` and thread interruption |
| frameworks/discussion/DiscussionBootTest.kt | a symlinked collection is unsynced across delete and restart | deferred | asserts the `Unsynced` cause is `symlink`. Needs `DiscussionBoot` and `LocalDiscussionStore` |
| frameworks/discussion/DiscussionBootTest.kt | an unreadable discussion at boot is failed and the root is synced | deferred | asserts `current` is `Synced(0)`. Needs `DiscussionBoot` |
| frameworks/discussion/DiscussionBootTest.kt | a failing commit at boot skips only that discussion | deferred | asserts `current` is `Synced(0)`. Needs `DiscussionBoot` |
| frameworks/discussion/DiscussionBootTest.kt | an unavailable root at boot is unsynced and never an empty listing | deferred | asserts `current` is `Unsynced`. Needs `DiscussionBoot` |
| frameworks/discussion/DiscussionBootTest.kt | a root found corpus missing after boot never serves an empty listing | deferred | asserts `current` is `Synced(0)`. Needs `DiscussionBoot` |
| frameworks/discussion/DiscussionBootTest.kt | an unverifiable head skips the sweep | deferred | asserts `current` is `Synced(0)`. Needs `DiscussionBoot` |
| frameworks/koin/DiscussionModuleTest.kt | real discussion module scope excludes disabled local roots from store sync and reparser | deferred | asserts the wired `scopeRoots` equals the enabled root. Needs the Koin module, which becomes the composition root |
| frameworks/koin/DiscussionConfigWiringTest.kt | production policy and facade honor disabled detail and PURGE with an enabled sibling | deferred | asserts the wired `scopeRoots` is the primary only. Needs the Koin module and `ConfigLoader` |
| nativeTest/frameworks/discussion/DiscussionConfigRestartNativeTest.kt | disable boot preserves authoritative bytes and history and reenable reparses and writes | deferred | asserts `scopeRoots` is the one enabled root (:152) among `DiscussionBoot` assertions. Needs `DiscussionBoot`, `ConfigLoader` and git |

Fixture-only uses, left out by the rule that only tests asserting about these types are ported: `domain/service/PolicyServiceTest.kt` (`seedAgent` mints through `ApiTokenService`), `domain/service/CheckApproveMatrixTest.kt`, `domain/service/DiscussionPolicyTest.kt`, `domain/service/IndexBuilderCheckpointTest.kt`, `domain/service/IndexHarness.kt`, `frameworks/ktor/RestHarness.kt`, `nativeTest/frameworks/ktor/NativeRestWiring.kt`, `nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt`, the harnesses `frameworks/mcp/McpHarness.kt` and `frameworks/ktor/AuthRouteHarness.kt`, and the route and MCP tests that mint or revoke through `apiTokens` only to seed an agent for a policy, role-resolution or CSRF assertion. Judgment call for the coordinator: `RuntimeCompositionArchitectureTest.kt` (text check of the `SecurityAssembly` signature naming `ApiTokenService`) is left out.

## Rust-only tests in this unit

No Kotlin counterpart. Added in the validator fix round for the decode fix and the hunk-merge boundary:

- `unified_diff::tests::a_surrogate_sequence_decodes_to_one_replacement_so_the_lines_match`
- `unified_diff::tests::a_truncated_surrogate_prefix_is_one_replacement_and_no_final_newline`
- `unified_diff::tests::seven_unchanged_lines_between_changes_start_two_hunks`
- `unified_diff::tests::six_unchanged_lines_between_changes_merge_into_one_hunk`

Added with the id providers. The first three pin exact ids that kotlin-stdlib 2.4.20's `Uuid.generateV7` minted for the same clock
and random bytes (a JVM oracle run, each scenario in a fresh generator state):

- `uuid_v7_id_provider::tests::the_generator_mints_what_kotlin_mints_for_the_same_clock_and_bytes`
- `uuid_v7_id_provider::tests::a_clock_before_1970_mints_what_kotlin_mints`
- `uuid_v7_id_provider::tests::a_clock_past_48_bits_keeps_its_low_bits_as_kotlin_does`
- `uuid_v7_id_provider::tests::concurrent_mints_from_one_state_never_repeat`
- `uuid_v7_id_provider::tests::every_random_bit_the_generator_reads_varies`
- `uuid_v7_id_provider::tests::the_production_generator_stamps_the_wall_clock`

Added with the `FrontmatterPatcher` port. Their expected values come from running the compiled Kotlin `FrontmatterPatcher`
on the same bytes:

- `frontmatter_patcher::tests::the_golden_fixture_directory_holds_exactly_the_ported_cases`: Kotlin builds its golden tests
  from the directory listing; this keeps the 38 hand-listed Rust cases equal to it
- `frontmatter_patcher::tests::each_refusal_carries_the_kotlin_message`
- `frontmatter_patcher::tests::the_encoding_check_runs_before_the_size_bound`
- `frontmatter_patcher::tests::the_strict_decode_refuses_what_the_jdk_decoder_reports`
- `frontmatter_patcher::tests::read_id_value_skips_a_line_that_java_dot_does_not_match`
- `frontmatter_patcher::tests::eol_rules_copy_the_opener_or_first_terminator`
- `frontmatter_patcher::tests::the_create_proposal_route_inputs_refuse_already_present_and_patch`
- `frontmatter_patcher::tests::the_adopt_cli_tree_patches_two_pages_and_refuses_the_quoted_key_one`
- `frontmatter_patcher::tests::the_create_proposal_route_bodies_patch_verbatim`
- `frontmatter_patcher::tests::a_block_exactly_at_the_bound_still_patches`

The three `IndexCollaboratorAuthorityTest` inventory rows above also cover `FrontmatterPatcher.kt`: its fixtures list the
file (:4417) and its declarations (:4551-4554).

Added with the admin-token and API-token port:

- `api_token_service::tests::verify_runs_exactly_once_for_an_unknown_id`: a short-circuit on an unknown id would skip the constant-time compare that the Kotlin test relies on.
- `admin_facade::tests::admin_facade_is_object_safe_and_thread_safe`: a compile-time check that `AdminFacade` is usable as `Arc<dyn AdminFacade>`.
- `admin_facade::tests::debug_output_does_not_print_the_one_time_plaintext`: `Debug` redacts the one-time plaintext and reset token, which Kotlin's data-class `toString` does not.

Added with the `SessionService`, `LoginService` and `SetupService` port:

- `setup_service::tests::a_reset_row_without_a_user_is_token_invalid_and_the_token_is_not_burned`: a RESET row with no
  `user_id` returns `TokenInvalid` before `markUsed` (SetupService.kt:151), so `used_at` stays unset, and the early outcome
  commits. No Kotlin test reaches that branch. Seen red with `mark_used` moved ahead of the check
- `setup_service::tests::a_token_consumed_between_the_pre_check_and_the_transaction_is_token_invalid_and_the_body_commits`:
  the in-body `mark_used` returning false, made deterministic by a hasher that consumes the token while it hashes. Kotlin
  reaches it only through the concurrent double-consume
- `setup_service::tests::consume_reset_rolls_the_token_and_the_hash_back_when_revoke_fails`: the reset transaction's
  rollback (token unused, hash unchanged, session live, then a replay of the same token resets). No Kotlin test fails the
  reset's revoke. Seen red when the fake commits every body

The `FakeArgon2` hasher panics when called on a thread that holds an open transaction. Every `setup_service` test and the two
`LoginRaceDisableTest` ports hash or verify through it, so they also check that argon2 work stays outside every transaction
(seen red with the `change_password` hash moved into the body). The six `LoginServiceTest` ports use `ScriptedHasher`, which
does not check this.

### Auth services: tests left out, with the reason

The rows above cover every test, found by `rg` over both test trees for the three files' type names, `setupServiceFixture`,
the `auth.setup` / `auth.login` / `auth.session` members and the five auth endpoints, whose assertion depends on what these
services return. Read and judged to need no row:

- Route refusals made before any service call, whose assertions are the route's own status and the absence of service work:
  LoginFlowTest "login refuses $label before password work or session creation", "raw CIO login refuses $label without
  authentication work", "accepted JSON media preserves the $label 400 contract", "insecure credential refusal precedes the
  login media boundary", "login stays absent in $mode mode", "a malformed login body → 400 invalid_auth_request, never 500",
  "AuthMode.OFF defaults the real auth harness to an open policy"; SetupMediaAdmissionTest "$message preserves
  accepted-media malformed JSON as 400", "$message extraction refusal precedes media admission"; SetupTokenTest "a token
  presented via the URL/query is NOT accepted (only the body)" (the body has no token, so the request fails to decode);
  BodyCredentialGateTest's five blank-field tests; CookieRefusal421Test (both tests assert only the 421 gate);
  PublicAllowlistLetsLoginThroughTest "anonymous GET /api/v1/session reaches the handler", "a GATED route (PUT a page)
  anonymous → 401 unauthorized", "under proxy mode: login/setup/admin-users STAY 404"; AuthDtoContentNegotiationNativeTest
  "valid plain form credentials cannot mint a native login cookie" and its two DTO round trips;
  OfflineLaunchConfigCliSmokeTest "builtin offline smoke reports $phase transport failure and settles only its owned
  children"; DisableUserAtomicTest "a non-existent userId returns false without opening a transaction" (the facade's
  pre-check, before any `SessionService` call).
- Fixture uses: a login, a bootstrap consume or a `SessionService.create` that only seeds a human principal or a cookie for
  a CSRF, policy, admission or routing assertion. `frameworks/ktor/CsrfTest.kt`, `BearerExemptCsrfTest.kt`,
  `GuardedApplicationFactoryTest.kt`, `AdminUserCrudTest.kt`'s other three tests, `frameworks/cli/SetupTokenCommandTest.kt`
  "a second setup-token WITHOUT --force on a now-non-empty DB refuses (exit 2)" and "--force mints regardless of DB state"
  (the consume only makes an enabled admin exist for the CLI gate), `CompanionProductionRoutingTest.kt`,
  `frameworks/local/CompanionAttachmentTest.kt`, `CompanionClientIsolationObservation.kt`,
  `CompanionProtectedRoutingTest.kt`, `nativeTest/frameworks/local/CompanionProtectedNativeTest.kt`, and the harnesses
  `domain/service/IndexHarness.kt`, `frameworks/ktor/AuthRouteHarness.kt`, `frameworks/ktor/RestHarness.kt`,
  `nativeTest/frameworks/ktor/NativeRestWiring.kt`.
- `frameworks/ktor/PrincipalExtractionSourceTest.kt` and `SessionCookieExtractionTest.kt` construct
  `SessionService.Authenticated` values as fakes for the cookie seam; their subject is the seam's decision.
- `frameworks/ktor/GuardedAdminFacadeTest.kt`: its subject is the facade, and it mocks `SessionService` and `SetupService`
  with relaxed MockK mocks; its rows are above.

The `repository.md` rows under "Transaction-contract tests" for SetupServiceTest, LoginServiceTest, LoginRaceDisableTest and
RevokeAllOnPasswordChangeTest name these same tests and point at the same Rust tests as the rows above.

Added with the `AgentDirectCommitDecision` port. The first two take their expected values from running the compiled Kotlin
`CommitGlob` (kotlin-stdlib 2.4.20, JDK 25.0.2) on the same inputs:

- `agent_direct_commit_decision::tests::matcher_agrees_with_the_kotlin_oracle_on_utf16_units_and_segment_shapes`: `?` is one
  UTF-16 unit (a lone `?` never matches an astral character, `??` does), `***` and `a**b` are within-segment patterns, NFC on
  both sides, literal `\` and `*`
- `agent_direct_commit_decision::tests::parse_rejections_carry_the_kotlin_messages`: the three messages, the Kotlin whitespace
  set (U+001F, U+3000 and U+00A0 are blank, U+0085 is not), `//docs` and `docs//`
- `agent_direct_commit_decision::tests::a_glob_authorizes_only_the_root_whose_key_declared_it`
- `agent_direct_commit_decision::tests::matcher_and_decision_replay_the_kotlin_oracle_file`: checks nothing unless
  `PLAINBASE_TEST_COMMIT_GLOB_ORACLE` names a file the JVM differential harness wrote, so no gate runs it. Run once outside the
  repository over 585,248 cases (48 fixed, 265,200 exhaustive over short globs and paths, 300,000 seeded random, 20,000
  decisions over multi-root glob lists) with zero mismatches; the same run with `?` broken to one code point reported 12,284

Added with the `DiscussionSyncState` port. No Kotlin test has it as its subject; the rows above that read it are deferred:

- `discussion_sync_state::tests::every_scope_root_starts_synced_at_generation_zero_in_the_given_order`
- `discussion_sync_state::tests::enter_moves_to_the_next_generation_and_keeps_the_latest_cause`
- `discussion_sync_state::tests::clear_if_clears_only_the_unsynced_generation_it_names`
- `discussion_sync_state::tests::the_generation_wraps_like_a_kotlin_long`
- `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call`
- `discussion_sync_state::tests::enter_runs_the_callback_after_publishing_and_outside_every_lock`
- `discussion_sync_state::tests::concurrent_enters_lose_no_generation`
- `discussion_sync_state::tests::attach_then_scan_never_misses_a_concurrent_enter`

Fixture-only uses of these two files, left out: the harnesses `frameworks/ktor/RestHarness.kt`, `MultiRootRestHarness.kt`,
`AuthRouteHarness.kt`, `nativeTest/frameworks/ktor/NativeRestWiring.kt`, `frameworks/discussion/DiscussionWorld.kt` and
`frameworks/mcp/McpDiscussionFixture.kt`; the tests that pass empty or fixed globs to reach another subject
(`GuardedApplicationFactoryTest.kt`, `TypedPageCreateTest.kt`, `IndexBuilderCheckpointTest.kt`,
`RootPinRestTest.kt` fixtures 1 (c-agent) and 3 (e-agent), and `ProposalApplyAuthzRouteTest.kt` "in-glob COMMIT agent create is
git-attributed to the agent", whose assertion is the git identity); and the tests that construct `DiscussionSyncState` or call
`enter` only to set up another subject (the remaining `DiscussionPageResolverTest.kt` tests, `IndexBuilderReindexTargetedTest.kt`,
`DiscussionRoutesTest.kt`, the remaining `DiscussionUnsyncedTest.kt` and `DiscussionReparseInterleavingTest.kt` tests).
`ServerRunTest.kt`, `ServerLifecycleLauncher.kt`, `ConfigSeparationArchitectureTest.kt`, `RuntimeCompositionArchitectureTest.kt`,
`PlainbaseConfigTest.kt` :117, `ManagedRootsConfigTest.kt` and `IndexModuleWiringTest.kt` name only the config strings or the
wiring field, not these types' behavior.

## Test fixtures, not tests

`server/src/test/kotlin/com/plainbase/domain/service/TestIdProvider.kt` and `TestProposalIdProvider.kt` are deterministic fakes of
`IdProvider` and `ProposalIdProvider` (`01900000-0000-7000-8000-%012d` and `01900000-0000-7000-9000-%012d` from a counter starting at 1).
They have no tests of their own and are not ported here; the units whose tests use them port them with those tests. The Rust ports take
`&self`, so a fake needs interior mutability for its counter.

## IdResolution, AmbiguousPageId and DiscussionReadFailed

No Kotlin test exercises `IdResolution`, `AmbiguousPageId` or `DiscussionReadFailed` alone, so no Kotlin test is ported
here. The rows below are the tests that assert a resolution variant, an `AmbiguousPageId` answer, or a
`DiscussionReadFailed` outcome or message, each deferred to the unit that owns the subject. `IdResolution.Ambiguous`
carries no default for `hasRetiredCandidate` in Rust; every constructor passes it.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/PageRootResolverResolveTest.kt | One always names a durable claimant: resolve(One).root in rootsHoldingId(id) | deferred | Needs `PageRootResolver` and the id_map repository, not ported. Asserts the `IdResolution.One` root |
| domain/service/PageRootResolverResolveTest.kt | no claimant -> None | deferred | Needs `PageRootResolver`, not ported. Asserts `IdResolution.None` |
| domain/service/PageRootResolverResolveTest.kt | COUNT is unconditional: two durable claimants -> Ambiguous, ranked in D7 order (never collapsed by a snapshot) | deferred | Needs `PageRootResolver`, not ported. Asserts the `IdResolution.Ambiguous` candidates in rank order |
| domain/service/PageRootResolverResolveTest.kt | an UNREGISTERED claimant is filtered out (detached root) | deferred | Needs `PageRootResolver`, not ported. Asserts the `IdResolution` root |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a DETACHED pin is None even when it durably binds the id | deferred | Needs `PageRootResolver`, not ported. Asserts `IdResolution.None` |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a REGISTERED pin that holds no live binding is None (fail-CLOSED, never a re-resolve) | deferred | Needs `PageRootResolver`, not ported. Asserts `IdResolution.None` |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a registered pin holding a LIVE binding is One(pin) | deferred | Needs `PageRootResolver`, not ported. Asserts `IdResolution.One` |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | ${surface.label}: an ambiguous id -> 409 ambiguous_page_id naming THIS endpoint's retry urls | deferred | Needs the REST routes and the `AmbiguousPageId` funnel, not ported. Asserts the 409 body built from the candidates |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | the AGENT PUT of an ambiguous id -> 409 - a separate facade arm from the human PUT, so it is pinned separately | deferred | Needs the REST PUT route and the mutating facade, not ported. Asserts the 409 |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | POST /changes edit of an ambiguous id -> 409 naming the BODY field, with NO retry url | deferred | Needs the proposal route, not ported. Asserts the 409 with no retry url |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | bare permalink /p/{id} of an ambiguous LIVE id -> 300 + one Link per candidate (rank order) | deferred | Needs the permalink route, not ported. Asserts the 300 `Link` list |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | bare permalink /p/{id} of an ambiguous RETIRED id -> 300 (the tombstone disambiguation) | deferred | Needs the permalink route, not ported. Asserts the 300 answer |
| frameworks/ktor/BareArmFailClosedTest.kt | R31: a SINGLE registered tombstone (no live) -> bare /p 410, bare REST read 404, bare propose StaleBase | deferred | Needs the bare-arm routes and `GuardedProposalFacade`, not ported. The real resolver over a registered tombstone answers `IdResolution.None`, and the test asserts the route answers |
| frameworks/ktor/BareArmFailClosedTest.kt | R31: TWO registered tombstones (no live) -> bare /p 300 disambiguating WHICH tombstone, D7 rank order | deferred | Needs the permalink route, not ported. The real resolver answers `IdResolution.None` for the purely-retired id, and the test asserts the 300 candidate order the route builds from the tombstones |
| frameworks/ktor/BareArmFailClosedTest.kt | R20/R21/R22/R22b: live in notes + a registered tombstone in main -> the fail-closed MIXED arms | deferred | Needs the bare-arm routes, not ported. The real resolver answers `IdResolution.Ambiguous` with the retired flag, and the test asserts the 300 and 409 answers, including the candidate rank order |
| frameworks/ktor/MarkdownRouteTest.kt | a permalink loser maps a second-read ambiguity to permalink 300 links | deferred | Needs the permalink route, not ported. Stubs a thrown `AmbiguousPageId` and asserts the 300 answer |
| nativeTest/frameworks/cli/ForceRetireCommandNativeTest.kt | force-retire un-wedges the id - a fresh resolver over the same file reads it as gone | deferred | Needs `ForceRetire` and the id map in the native image, not ported. Asserts `IdResolution.None` from the resolver |
| nativeTest/frameworks/sqldelight/DualRootIdentitySurvivalTest.kt | a cross-root duplicate id survives displacement and reclaim in-image | deferred | Needs `PageRootResolver` and the id map in the native image, not ported. Asserts `IdResolution.Ambiguous` |
| domain/service/DiscussionUnsyncedTest.kt | an unsynced page discussion count is refused before reading marker files | deferred | Needs `SyncedDiscussionIndex` and the discussion store, not ported. Asserts a thrown `DiscussionReadFailed` |
| domain/service/DiscussionUnsyncedTest.kt | a page count database failure enters unsynced and surfaces as a discussion read failure | deferred | Needs `SyncedDiscussionIndex` and the discussion store, not ported. Asserts a thrown `DiscussionReadFailed` |
| domain/service/DiscussionUnsyncedTest.kt | a failed detail read throws | deferred | Needs `DiscussionReads`, not ported. Asserts a thrown `DiscussionReadFailed` |
| domain/service/DiscussionUnsyncedTest.kt | a failed or partial visit is never served | deferred | Needs `DiscussionReads`, not ported. Asserts a thrown `DiscussionReadFailed` |
| domain/service/DiscussionUnsyncedTest.kt | a symlinked marker is rejected during a page listing | deferred | Needs `DiscussionReads`, not ported. Asserts a thrown `DiscussionReadFailed` |
| domain/service/DiscussionUnsyncedTest.kt | a marker read failure does not hide an unknown page | deferred | Needs `DiscussionReads`, not ported. Asserts a thrown `DiscussionReadFailed` and its message `discussion read failed for root docs: marker failed` |
| domain/service/DiscussionAnchorMatchesTest.kt | a failed marker read in a match throws | deferred | Needs `AnchorMatches`, not ported. Asserts a thrown `DiscussionReadFailed` and its message |
| frameworks/discussion/DiscussionReadsTest.kt | detail refuses a second selected-read change | deferred | Needs `DiscussionReads` and the discussion store, not ported. Asserts a thrown `DiscussionReadFailed` (:307) |
| frameworks/discussion/DiscussionBootTest.kt | a symlinked collection is unsynced across delete and restart | deferred | Needs `DiscussionBoot` and `DiscussionReads`, not ported. Asserts a thrown `DiscussionReadFailed` from `rootDiscussions` (:203) |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `DiscussionReadFailed.kt` and `IdResolution.kt` (:4415, :4418). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `DiscussionReadFailed`, `IdResolution` with its three variants, and `AmbiguousPageId` (:4519, :4555-4556). Checks the Kotlin source tree, not behavior |

Left out: `frameworks/ktor/GuardedDiscussionFacadeTest.kt` stubs `IdResolution.One` as the resolver's answer for a facade
test whose assertions are on the facade's outcome.

Rust-only tests in this section (no Kotlin counterpart, pinning the Kotlin messages and the cause chain; the four expected
messages are also what the compiled Kotlin `AmbiguousPageId` and `DiscussionReadFailed` give on the same inputs):
`id_resolution::tests::the_ambiguous_message_names_the_candidates_in_rank_order`,
`id_resolution::tests::the_mixed_case_adds_the_retired_clause_before_the_remedy`,
`id_resolution::tests::the_resolution_variants_compare_by_their_fields`,
`discussion_read_failed::tests::the_message_names_the_root_and_the_reason`,
`discussion_read_failed::tests::a_cause_is_the_source_and_is_not_part_of_the_message`.

## UrlAliasRegistry

No Kotlin test has `UrlAliasRegistry.kt` as its subject, so nothing is ported word for word. Found by `rg` over both test
trees for `UrlAliasRegistry`, `aliasRegistry`, `registry.find`, `registry.all`, `registry.register`, `aliases.all()`,
`dropShadowed`, test names containing `alias`, and every `MovedPermanently` assertion. The rows below are the tests whose
asserted value comes out of the registry's `find`, `all` or constructor load; each needs `IndexBuilder`, the REST harness
or the SQLDelight adapter, none of which is ported.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/IndexPublicationStateTest.kt | should publish updated content without an obsolete plural observation read | deferred | asserts `graph.aliases.find(old-slug)` is the updated page (:95) after a rebuild's move alias. Needs `IndexBuilder` and the SQLDelight repositories |
| domain/service/IndexPublicationStateTest.kt | should propagate required singular observation failure and recover on retry | deferred | asserts `graph.aliases.all()` equals the pre-failure snapshot after a failed rebuild (:114, :127, value equality) and `find(old-slug)` after the retry (:147). Needs `IndexBuilder`. The registry half (a held snapshot is not changed by a later write) is the extra test `url_alias_registry::tests::a_snapshot_taken_before_a_write_is_not_changed_by_it` |
| domain/service/IndexBuilderFixtureTest.kt | redirect_from on deploy-guide registers an alias through the same URL construction | deferred | asserts `harness.registry.find(old/deployment)` is the deploy guide (:75). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | move alias: re-index after a move records old path -> id; a second move collapses the chain | deferred | asserts `harness.registry.all()` with `shouldContainExactly` after each move (:94, :100). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | a move alias never displaces a new live canonical that claims the vacated path | deferred | asserts `harness.registry.find(docs/start)` is null (:125). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | a slug-only change is a move too: editing frontmatter slug records the old canonical path | deferred | asserts `harness.registry.find(guide)` (:229). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | live canonical shadows an alias: the alias is dropped and a redirect_conflict issue persisted | deferred | asserts `find(docs/start)` before (:243) and after (:251) the shadow sweep that calls `dropShadowed`. Needs `IndexBuilder` and `IndexHarness`. The registry half is the extra test `url_alias_registry::tests::drop_shadowed_removes_the_hit_and_keeps_the_order_of_the_rest` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from claiming a live canonical path is refused with a redirect_conflict issue | deferred | asserts `harness.registry.find(real)` is null (:267). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from registers and survives a rescan; scalar form is accepted (the §C2 list collapse) | deferred | asserts `harness.registry.find(old/guide)` before and after a rescan (:281, :283). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from onto a path already aliased to a DIFFERENT page names the incumbent's BARE id, not its RootedPageId | deferred | asserts `harness.registry.find(shared)` keeps the incumbent (:300, :308). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | the first page claiming a redirect_from keeps it when another page makes the same claim | deferred | asserts `harness.registry.find(shared)` (:325). Needs `IndexBuilder` and `IndexHarness` |
| domain/service/IndexBuilderMultiRootTest.kt | R19: a cross-root 'move' records NO alias - a bare-id cross-root move is undecidable (per-root identity, C5) | deferred | asserts `world.aliasRegistry.find` is null in both roots (:460, :461). Needs `IndexBuilder` and the SQLDelight repositories |
| domain/service/IndexBuilderMultiRootTest.kt | R19: a SAME-root move still records its alias in that root's namespace | deferred | asserts `world.aliasRegistry.find(extra, notes/origin)` (:479). Needs `IndexBuilder` |
| domain/service/IndexBuilderMultiRootTest.kt | the rooted checkpoint closes a down-time SAME-root move: the first rebuild aliases from the persisted (root, url) | deferred | asserts `world.aliasRegistry.find(extra, notes/origin)` (:498). Needs `IndexBuilder` and the rusqlite checkpoint adapter (the port is ported, `repository/page_checkpoint_repository.rs`) |
| domain/service/IndexBuilderCheckpointTest.kt | a MATERIALIZED page moved while the server was down records its alias from the checkpoint; the old URL 301s | deferred | the restarted process builds a fresh registry over the same database; the 301 and its `Location` (:96-98) come from that registry's `find`. Needs `IndexBuilder`, the restartable harness and the REST module |
| nativeTest/domain/service/IndexBuilderNativeTest.kt | rebuild publishes a snapshot with canonical URLs and a rescan after a move records the alias | deferred | asserts `registry.find(docs/start)` is not null (:78). Needs `IndexBuilder`, `LocalContentStore` and the SQLDelight repositories |
| frameworks/ktor/MultiRootRuntimeTest.kt | a LIVE cross-root alias whose target root is DOWN keeps the promise: by-path 503, /docs redirects then the permalink 503s | deferred | seeds `harness.index.registry.register` (:556); the by-path 503 and the 301 `Location` `/p/extra/<id>` (:563-572) need `find` to return the cross-root target. Needs the multi-root REST harness |
| frameworks/ktor/MultiRootRuntimeTest.kt | a LIVE cross-root alias whose target root is UP but whose page is unwitnessed: by-path 503 absence_unverified | deferred | seeds `harness.index.registry.register` (:590); the 503 `absence_unverified` (:596-598) needs `find` to return the target. Needs the multi-root REST harness |
| frameworks/ktor/RestRedirectTest.kt | moving a page 301s its old /docs URL to the new one (one hop), recorded at rescan | deferred | the 301 `Location` after a rescan (:53-62) comes from the move alias's `find`. Needs the REST harness |
| frameworks/ktor/RestRedirectTest.kt | redirect_from: a root-qualified alias URL is ONE 301 hop to the canonical URL; the rootless form is a miss | deferred | the 301 `Location` (:70-72) comes from `find`. Needs the REST harness |
| frameworks/ktor/RestRedirectTest.kt | an alias to a collision loser 301s to its /p/{root}/{id} permalink: its one durable URL | deferred | the 301 to the permalink (:92-99) comes from `find`. Needs the REST harness |
| frameworks/ktor/RestRoutingTest.kt | by-path resolves canonical AND alias paths; the alias response carries the CURRENT canonical url | deferred | the by-path 200 with the deploy guide's id (:138-142) comes from `find`. Needs the REST harness |
| frameworks/ktor/MarkdownRouteTest.kt | REST Markdown is the indexed source while JSON stays byte-identical | deferred | the by-path read of the alias `old/deployment` with `Accept: text/markdown` (:76-78) serving the deploy guide's source bytes (:89) comes from `find`. Needs the REST harness |
| frameworks/ktor/MarkdownRouteTest.kt | ordinary document URLs serve Markdown directly but keep shells and aliases for HTML | deferred | the alias URL serving the source Markdown (:115-118) comes from `find`. Needs the REST harness |
| frameworks/ktor/ShellCachePolicyTest.kt | /docs/old/deployment redirects without Cache-Control | deferred | one row of the `$path redirects without Cache-Control` data table (:82); its 301 `Location` comes from `find`. Needs the REST harness |
| frameworks/ktor/MoveFileIntegrationTest.kt | master criterion: a materialized id survives a file move across a rescan | deferred | the old URL's 301 `Location` (:73-75) comes from the move alias's `find`. Needs `AdoptCommand` and the REST harness |
| frameworks/ktor/WriteRouteCreateTest.kt | a create whose URL is owned by an existing redirect_from alias is 409 slug_conflict | deferred | the 409 needs `WritePipeline.kt:341`'s `find` to return the alias target, and the by-path 200 at :844-846 comes from `find`. Needs `WritePipeline` and the REST harness |

Fixture-only uses, left out because a broken `find` or `register` would not change their assertion: the harnesses and worlds
that construct a registry (`domain/service/IndexHarness.kt`, `AbsenceWorld.kt`, `SearchRetirementWorld.kt`,
`frameworks/objectstore/ObjectAbsenceWorld.kt`, `frameworks/ktor/RestHarness.kt`, `AuthRouteHarness.kt`,
`nativeTest/frameworks/ktor/NativeRestWiring.kt`), and the tests that only pass one into another subject
(`RootDeleteAuthorityTest.kt`, `RequireDistinctIdsTest.kt`, `IndexBuilderReindexTargetedTest.kt`,
`IndexSourceReaderIssueBufferingTest.kt`, `IndexIdentityAssignmentsTest.kt`, `frameworks/cli/LostDataDirRecoveryTest.kt`,
`frameworks/objectstore/ObjectListReadCompletenessTest.kt`, `frameworks/sqldelight/AppDbMigrationTest.kt` at :631,
`nativeTest/acceptance/Phase1AcceptanceNativeTest.kt`, `nativeTest/domain/service/WritePipelineNativeTest.kt`,
`nativeTest/frameworks/search/SearchRetirementWiringNativeTest.kt`,
`nativeTest/frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest.kt`). Seeding uses whose assertion holds
whether or not `find` returns the seeded alias: `frameworks/ktor/ProposalContentPolicyTest.kt` "hidden proposals disclose
nothing and remain pending until the target is re-included" (asserts null), `WriteRouteCreateTest.kt` "a create whose URL
matches a DANGLING alias (target page absent) is 201, not blocked", and `MultiRootRuntimeTest.kt` "a DANGLING alias (target
id unbound) whose stored root is DOWN: by-path 404 and /docs serves the shell - never a 503/redirect". Wiring checks:
`frameworks/runtime/IndexRuntimeFactoryTest.kt` and `frameworks/koin/IndexModuleWiringTest.kt` assert the same registry
instance is shared (`shouldBeSameInstanceAs`), a property of the composition root. `RuntimeCompositionArchitectureTest.kt`
(:177) and the `IndexCollaboratorAuthorityTest.kt` inventories (:2795, :4426, :4437, :4627) check the Kotlin source tree,
not behavior. `acceptance/Phase1AcceptanceTest.kt` "chunk-6 move-file/permalink/alias master criterion is part of the gate"
asserts only that the selected `MoveFileIntegrationTest` suite passed; that test has its own row above.
`frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt` has its rows in `ledger/domain/repository.md`.
Assertions on the repository's row rather than the registry get no row here: the `SqlDelightUrlAliasRepository.find` calls in
`AppDbMigrationTest.kt` (:357-361), and three `IndexBuilder`-subject tests in `IndexBuilderCheckpointTest.kt` that assert only
that `harness.aliases.find(...)` (the repository) is null: "companion (§5.2 trade-off pinned): an UNMATERIALIZED page moved
while down gets a fresh id and no alias" (:115), "advisory: a checkpoint deleted before startup degrades to exactly the
pre-Phase-2 behavior" (:132) and "advisory: garbage checkpoint rows load as the empty checkpoint: rebuild succeeds, no alias,
no error" (:150). The repository `find` calls at `IndexBuilderFixtureTest.kt` :76 and `IndexBuilderRescanTest.kt` :105-106
sit inside tests that already have a row above.

### Rust-only tests for UrlAliasRegistry

No Kotlin counterpart. Each runs the registry over an in-test `FakeAliases` table (a `Mutex<Vec<UrlAlias>>` with a
failure switch and a call counter):

- `url_alias_registry::tests::construction_loads_every_persisted_alias_once_and_find_reads_only_memory`: one repository
  call at construction, the load order kept, a repeated path at its first position with its last target (`associate`),
  and `find` never calling the repository
- `url_alias_registry::tests::a_failed_load_fails_construction`
- `url_alias_registry::tests::register_writes_through_and_re_registering_re_points_the_path_in_place`
- `url_alias_registry::tests::a_failed_register_leaves_the_view_unchanged`: seen red with the view updated before the
  repository result is checked
- `url_alias_registry::tests::a_snapshot_taken_before_a_write_is_not_changed_by_it`
- `url_alias_registry::tests::drop_shadowed_on_a_memory_miss_never_touches_the_repository`: seen red with the memory probe
  removed
- `url_alias_registry::tests::drop_shadowed_keeps_the_view_when_the_repository_drops_nothing`
- `url_alias_registry::tests::drop_shadowed_removes_the_hit_and_keeps_the_order_of_the_rest`: seen red with
  `swap_remove` in place of `shift_remove`
- `url_alias_registry::tests::a_failed_drop_shadowed_leaves_the_view_unchanged`
- `url_alias_registry::tests::the_registry_and_its_snapshots_can_be_shared_across_threads`: compile-time `Send + Sync`
  check

## PageIdentityService

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| PageIdentityServiceTest.kt | valid frontmatter id wins over id_map and minting | `page_identity_service::tests::valid_frontmatter_id_wins_over_id_map_and_minting` | ported, same inputs; `TestIdProvider` is an in-test fake with an atomic counter |
| PageIdentityServiceTest.kt | a shape-invalid frontmatter id is treated as absent (§A4 spec-owned validity, not JDK leniency) | `page_identity_service::tests::a_shape_invalid_frontmatter_id_is_treated_as_absent_a4_spec_owned_validity_not_jdk_leniency` | ported, same inputs (`1-1-1-1-1`, map entry `f47ac10b-...`) |
| PageIdentityServiceTest.kt | a well-formed v4 frontmatter id is accepted as valid identity (version-agnostic, owner ruling) | `page_identity_service::tests::a_well_formed_v4_frontmatter_id_is_accepted_as_valid_identity_version_agnostic_owner_ruling` | ported, same v4 input |
| PageIdentityServiceTest.kt | no valid frontmatter id, no map entry -> a fresh UUIDv7 is minted | `page_identity_service::tests::no_valid_frontmatter_id_no_map_entry_a_fresh_uuidv7_is_minted` | ported, asserts the source only, as Kotlin does |
| PageIdentityServiceTest.kt | no valid frontmatter id, map entry present -> the map entry is kept | `page_identity_service::tests::no_valid_frontmatter_id_map_entry_present_the_map_entry_is_kept` | ported, same inputs |
| PageIdentityServiceTest.kt | duplicate frontmatter id (copied file): previously-bound path keeps it, copy gets a fresh id + issue | `page_identity_service::tests::duplicate_frontmatter_id_copied_file_previously_bound_path_keeps_it_copy_gets_a_fresh_id_issue` | ported; `issue` is taken through a helper that panics on any other variant, as `shouldBeInstanceOf` fails |
| PageIdentityServiceTest.kt | the within-root policy ignores supersedability entirely: the previously-bound path keeps the id either way | `page_identity_service::tests::the_within_root_policy_ignores_supersedability_entirely_the_previously_bound_path_keeps_the_id_either_way` | ported, same inputs as the copied-file case |
| PageIdentityServiceTest.kt | duplicate rescan is stable: a copy with an existing id_map binding keeps it (source ID_MAP), no fresh mint | `page_identity_service::tests::duplicate_rescan_is_stable_a_copy_with_an_existing_id_map_binding_keeps_it_source_id_map_no_fresh_mint` | ported, same inputs |
| PageIdentityServiceTest.kt | frontmatter id already bound to THIS path is honored (re-adoption, not a duplicate) | `page_identity_service::tests::frontmatter_id_already_bound_to_this_path_is_honored_re_adoption_not_a_duplicate` | ported, same inputs |
| PageIdentityServiceTest.kt | a cross-root duplicate is NOT a contest (per-root identity, C5): BOTH roots keep the same id, no issue | `page_identity_service::tests::a_cross_root_duplicate_is_not_a_contest_per_root_identity_c5_both_roots_keep_the_same_id_no_issue` | ported, both roots asserted as in Kotlin |
| PageIdentityServiceTest.kt | within-root loser: a mappedId ANOTHER claimant has already won is never reused - it mints fresh | `page_identity_service::tests::within_root_loser_a_mapped_id_another_claimant_has_already_won_is_never_reused_it_mints_fresh` | ported, same inputs; test name keeps the Kotlin word `mappedId` as `mapped_id` |
| RequireDistinctIdsTest.kt | IndexBuilder: a plan with ONE id for TWO pages throws BEFORE anything is bound - the id_map is untouched | deferred | Needs `IndexBuilder` (rebuild path), not ported. Asserts the thrown check and the untouched id_map |
| RequireDistinctIdsTest.kt | AdoptionPass: the SAME plan throws on the arm that makes it durable - no bind, no file rewritten | deferred | Needs `AdoptionPass`, not ported. Asserts the thrown check, the untouched id_map and the unchanged file |
| RequireDistinctIdsTest.kt | the CONTROL: the same corpus with a HONEST id provider binds both pages, distinctly | deferred | Needs `IndexBuilder`, not ported. Asserts two distinct ids and two bindings |
| RequireDistinctIdsTest.kt | R14: the SAME id in two DIFFERENT roots passes - a cross-root duplicate is legal per-root | `page_identity_service::tests::r14_the_same_id_in_two_different_roots_passes_a_cross_root_duplicate_is_legal_per_root` | ported, same two entries; asserts `Ok(())`, the Kotlin "no throw" |
| RequireDistinctIdsTest.kt | R14: the SAME id twice in ONE root still throws, naming ONE id for SEVERAL pages | `page_identity_service::tests::r14_the_same_id_twice_in_one_root_still_throws_naming_one_id_for_several_pages` | ported; asserts the returned `Err` and that its message contains the substring the Kotlin `shouldContain` checks |
| IndexIdentityAssignmentsTest.kt | registered but unscanned root keeps its incumbent and reassigns a competing claim | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the `DuplicateId` that `resolve` returns |
| IndexIdentityAssignmentsTest.kt | pre-pass id-map loser keeps its duplicate issue while binds replay in order | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the `DuplicateId` order |
| IndexIdentityAssignmentsTest.kt | later bind refusal leaves earlier durable effects and the old publication holder | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the `DuplicateId` recorded before the refusal |
| IndexIdentityAssignmentsTest.kt | mixed scan identity and alias issues retain their exact persisted order | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the persisted `IdentityIssue` order |
| IndexIdentityAssignmentsTest.kt | direct helper: identity issues are persisted before immediate ordered append | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the persisted `DuplicateId` values |
| AdoptionPassTest.kt | materialize: 100% of accepted pages patched (single-insertion byte-diff), second run = zero writes | deferred | Needs `AdoptionPass`, not ported. Asserts every page's `FRONTMATTER` source from `resolve` |
| AdoptionPassTest.kt | duplicate-id fixture: the previously-bound path keeps the id, the copy is reassigned and the issue persisted | deferred | Needs `AdoptionPass`, not ported. Asserts the `Source.MINTED` copy and its `DuplicateId` |
| AdoptionPassTest.kt | a MATERIALIZED page moved out keeps its id; the id-less newcomer at the vacated path does not inherit it | deferred | Needs `AdoptionPass`, not ported. Asserts the `FRONTMATTER` source of the moved page |
| AdoptionPassTest.kt | a page already carrying a valid frontmatter id is honored and bound as materialized | deferred | Needs `AdoptionPass`, not ported. Asserts the `FRONTMATTER` source |
| AdoptionPassTest.kt | cross-root duplicate: the higher-ranked root keeps its own id AND the lower-ranked owner keeps theirs (no contest) | deferred | Needs `AdoptionPass`, not ported. Asserts the `FRONTMATTER` source of the winner |
| AdoptionPassTest.kt | a page's id_map-only claim in another root is honored - a cross-root duplicate is not a contest | deferred | Needs `AdoptionPass`, not ported. Asserts the `ID_MAP` source |
| AdoptionPassTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | Needs `AdoptionPass`, not ported. Asserts the `ID_MAP` source and the `DuplicateId` `keptPath` |
| AdoptionPassTest.kt | a page keeps its frontmatter id even when its stale id_map row names an id another root just claimed | deferred | Needs `AdoptionPass`, not ported. Asserts the `FRONTMATTER` source |
| IndexBuilderRescanTest.kt | a pasted copy does NOT take an UNMATERIALIZED page's id: the previously-bound path keeps it (master plan 5.2) | deferred | Needs `IndexBuilder`, not ported. Asserts the single persisted `DuplicateId` and the `DuplicateId` count |
| IndexBuilderRescanTest.kt | two files swapping ids: the claimant reassigns and the abandoned id is RETIRED, not handed over | deferred | Needs `IndexBuilder`, not ported. Asserts the persisted `DuplicateId` |
| IndexBuilderMultiRootTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | Needs `IndexBuilder`, not ported. Asserts the persisted `DuplicateId` |
| (Rust-only, no Kotlin counterpart) | `page_identity_service::tests::reassign_keeps_a_mapped_id_this_path_already_owns_and_still_records_the_duplicate` | Rust-only | Pins reassign's `owner == path` arm (Kotlin PageIdentityService.kt:168). Both sides give ID_MAP plus a DuplicateId, as the validator confirmed |
| (Rust-only, no Kotlin counterpart) | `page_identity_service::tests::require_distinct_ids_names_duplicate_groups_in_plan_order` | Rust-only | Pins the hazard 3 message order (plan insertion order) and the exact `DuplicateIdsInRoot` text |
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | Lists the Kotlin source files of the service package by reading their text. `PageIdentityService.kt` appears only as a name in the expected set |
| IndexCollaboratorAuthorityTest.kt | service non-class declaration inventory | not applicable | Reads the Kotlin source text for top-level declarations. The expected `requireDistinctIds` entry is a source inventory, not behavior; the Rust tests above cover the function |
| IndexCollaboratorAuthorityTest.kt | dependency public authority exposure | not applicable | JVM reflection over the class's public surface. Checks Kotlin class shape, not behavior |

## BindingVisibility

The `BindingVisibilityTest.kt` rows are in `repository.md` (`### Supersession gate`) and point at `binding_visibility::tests`.
The pass-level tests below are not in the earlier sections. Each one's outcome is decided by one arm of `BindingVisibility`
(named in its reason), so it is deferred with the pass that owns it. Matched by test name and by the arm the test
names, not by tracing the pass; the pass rows above already cover the other tests that route through this file.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| AdoptionPassTest.kt | two files swapping ids: adopt reassigns the claimant and does not resolve an id its own bind will refuse | deferred | Needs `AdoptionPass`, not ported. The gate answer it depends on is `is_owner`'s different-id row (`binding_visibility::tests::is_owner_a_witnessed_file_carrying_a_different_id_is_re_identification_the_incumbent_still_owns_the_old_id`, ported) |
| AdoptionPassTest.kt | a visible duplicate cannot displace a hidden materialized incumbent and reinclude restores it | deferred | Needs `AdoptionPass`, not ported. The gate answer it depends on is the ineligible arm of `is_live` (`binding_visibility::tests::an_ineligible_incumbent_remains_an_identity_owner_but_is_not_supersedable`, ported) |
| AdoptionPassTest.kt | a configured root this pass has no source for is untouched - the claimant keeps its own id, no contest | deferred | Needs `AdoptionPass`, not ported. The gate answer it depends on is the unscanned-root arm of `is_live` (`binding_visibility::tests::unscanned_but_registered_root_always_an_untouchable_live_owner`, ported) |
| AdoptionPassTest.kt | PREVIEW over a same-id page in a sourceless root persists NOTHING - no bind, no row, no issue | deferred | Needs `AdoptionPass`, not ported. The gate answer it depends on is the unscanned-root arm of `is_live` (`binding_visibility::tests::unscanned_but_registered_root_always_an_untouchable_live_owner`, ported) |
| AdoptionPassTest.kt | a binding under an UNREGISTERED root coexists with the live main claim - no supersede, no issue (detached, D2) | deferred | Needs `AdoptionPass`, not ported. The gate answer it depends on is the detached arm of `is_live` (`binding_visibility::tests::unregistered_root_detached_not_an_owner_at_all_d2_the_boot_warn_is_its_visibility`, ported) |
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `BindingVisibility.kt` (:4412). Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names the `BindingVisibility` object (:4508). Checks the Kotlin source tree, not behavior |

## LinkResolver

Found by `rg` over both test trees for `LinkResolver`, `LinkContext`, `linkResolver` and `link-resolution`. The Rust
tests are in `service/link_resolver.rs`; the Kotlin fixture `FixtureIndexStub.kt` and the helpers `GoldenTsv.load`,
`withTempTree` and `writePage` are ported inside its `mod tests`. Kotlin generates one test per golden row; the Rust
walks all 34 rows in one test and names the row in every failure message, so each dynamic family is one Rust test.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/LinkResolutionGoldenTest.kt | the golden corpus is fully transcribed (34 rows) | link_resolver::the_golden_corpus_is_fully_transcribed_34_rows | |
| domain/service/LinkResolutionGoldenTest.kt | row $rowNo: "$link" -> $expectedOutcome ${expectedUrlOrHint.ifEmpty { "" }} (one dynamic test per row of `golden/link-resolution.tsv`, 34 rows) | link_resolver::row_row_no_link_expected_outcome_expected_url_or_hint | One test over the 34 rows with Kotlin's `assertOutcome`: the page URL against the NFC of the golden value, other URLs as written, broken rows by `BrokenReason` wire value |
| domain/service/LinkResolutionGoldenTest.kt | ordinary mmd links browse while image mmd links fetch guarded source bytes | link_resolver::ordinary_mmd_links_browse_while_image_mmd_links_fetch_guarded_source_bytes | |
| domain/service/SchemeAllowlistPropertyTest.kt | any scheme not on the allowlist resolves to blocked_scheme | link_resolver::any_scheme_not_on_the_allowlist_resolves_to_blocked_scheme | proptest with 1000 cases (Kotest's default) and no seed, as in Kotlin. Same generator as `Arb.stringPattern("[A-Za-z][A-Za-z0-9+.-]{0,6}")`: one of the 52 letters, then 0 to 6 of the 65 scheme characters, filtered on `lowercase()` not in the allowlist |
| domain/service/SchemeAllowlistPropertyTest.kt | allowed schemes always pass through as external, in any letter casing | link_resolver::allowed_schemes_always_pass_through_as_external_in_any_letter_casing | proptest with 1000 cases and no seed: one allowlisted scheme picked uniformly, each letter uppercased on a coin flip |
| frameworks/spike/ContractSmokeSpikeTest.kt | LINK spike row $rowNo: "$link" -> $expectedClass (one dynamic test per row of `golden/link-resolution.tsv`) | link_resolver::link_spike_row_row_no_link_expected_class | One test over the 34 rows with Kotlin's `assertLink`, which compares the page URL as written, without the golden test's NFC |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass (one dynamic test per renderable row of `golden/link-resolution.tsv`) | deferred | Needs the Markdown renderer (`FlexmarkRenderer`), not ported. Asserts the rendered `href` or `src`, or the inert `data-pb-link-error` class, that the renderer copies from this resolver's outcome |
| frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | deferred | Needs the Markdown renderer, not ported. The rendered `broken_missing` class is this resolver's outcome for the reference destination |
| acceptance/ForeverApiGoldenSuite.kt | PB-LINK-1: the link-resolution golden corpus (34 rows + corpus-size pin) | deferred | Runs the Kotest `LinkResolutionGoldenTest` class through `SelectedSuite` and requires at least 35 tests (:212). The Rust walks the 34 rows in link_resolver::row_row_no_link_expected_outcome_expected_url_or_hint and pins the count in link_resolver::the_golden_corpus_is_fully_transcribed_34_rows. The suite wrapper belongs to the acceptance harness |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` names `LinkResolver.kt` (:4421). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` names `LinkResolver`, `LinkResolver.LinkContext` and `LinkResolver.Companion` (:4567-4568). Checks the Kotlin source tree, not behavior |

The SLUG half of `ContractSmokeSpikeTest.kt` has its row in `ledger/domain/render.md`. Tests that observe this resolver
only through the renderer or the link checker (`SanitizationTest.kt`, `CalloutsTaskListsTest.kt`, `SourceRangesTest.kt`,
`native: CalloutsTaskListsNativeTest.kt`, `ReadGoldenTest.kt` validate-links, the `Phase1AcceptanceTest.kt` link gate and
its native twin) have their rows in `ledger/domain/model.md`, deferred on those subjects.

### Rust-only tests for LinkResolver

No Kotlin counterpart:

- `link_resolver::tests::resolution_branches_match_the_compiled_kotlin_resolver`: 43 cases over a fixed path table whose
  URLs name the method that built them, covering branches no golden row reaches (`ambiguous` for a page, an extensionless
  page and an asset; the extensionless rescue falling back to the bare asset form; an extensionless `.md` page winning
  over a same-named asset, and its page-form rescue deciding before two asset hits; image versus ordinary asset URLs;
  an asset `?query#fragment`; README fallback and index precedence; a `.md`-named directory; a directory shadowing a
  same-named page; a NUL from `%00`; root-level targets; a `#` and a `?` inside fragments). Expected values from the
  compiled Kotlin `LinkResolver` over the same table. Seen red three ways, each restored: the directory index names
  swapped, the extensionless page and asset arms swapped, and the rescue candidates reversed
- `link_resolver::tests::scheme_prefix_reproduces_the_java_find_of_the_scheme_pattern`: the hand-written scheme matcher
  against `java.util.regex` on 27 inputs (later positions, `_`, non-ASCII letters, the Kelvin sign, line terminators)
- `link_resolver::tests::split_once_cuts_at_the_first_delimiter_and_keeps_an_empty_tail`
- `link_resolver::tests::the_fixture_slug_reader_matches_the_java_pattern`: the fixture's hand-written `slug:` matcher
  against `java.util.regex` on 15 lines
- `link_resolver::tests::link_context_defaults_to_ordinary_as_the_kotlin_default_argument`

## CanonicalUrlBuilder

`CanonicalUrlBuilderTest.kt` is ported whole. Rust tests are in `service/canonical_url_builder.rs`, written below as
`canonical_url_builder::tests::<name>`.

Row rule: a row for each Kotlin test whose asserted value is produced by `CanonicalUrlBuilder` and reaches the assertion
unchanged except for the root prefix and percent-encoding: a page's `url`, `urlPath` or `slug`, a folder's tree `url`, a
`PathSlugCollision` issue, or an alias path converted by `redirectUrlPath`; plus the route tests whose names are about
canonical slugs or collision losers. Found by `rg` over `server/src/test/kotlin` and `server/src/nativeTest/kotlin` for
`CanonicalUrlBuilder`, `PathSlugCollision|PATH_SLUG_COLLISION|redirect_from|folderUrlPaths|redirectUrlPath|slugOverride`,
`FolderUrlWalk|slug_conflict|create_slug_conflict` and `canonical-urls`, and over `server/src/test/kotlin` for test names
matching (case-insensitive) `slug|collision|canonical|url path|folder url|landing|segment`, kept to `domain/service`,
`frameworks/ktor`, `frameworks/mcp` and `acceptance`; then reading each hit's assertion. `WriteGoldenTest.kt` was read
whole for `url` assertions.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/CanonicalUrlBuilderTest.kt | ancestor segments and the page slug are slugified; frontmatter slug overrides the stem | `canonical_url_builder::tests::ancestor_segments_and_the_page_slug_are_slugified_frontmatter_slug_overrides_the_stem` | ported, same inputs and values |
| domain/service/CanonicalUrlBuilderTest.kt | a _folder.yaml slug override replaces the directory segment and is itself slugified | `canonical_url_builder::tests::a_folder_yaml_slug_override_replaces_the_directory_segment_and_is_itself_slugified` | ported |
| domain/service/CanonicalUrlBuilderTest.kt | empty slugification results fall back to the frozen literals: page / folder | `canonical_url_builder::tests::empty_slugification_results_fall_back_to_the_frozen_literals_page_folder` | ported |
| domain/service/CanonicalUrlBuilderTest.kt | same-parent page collision: raw-unsigned-byte-order winner owns the path; loser url is null + issue | `canonical_url_builder::tests::same_parent_page_collision_raw_unsigned_byte_order_winner_owns_the_path_loser_url_is_null_issue` | ported; `shouldContainExactly` is `assert_eq!` on the issue `Vec` |
| domain/service/CanonicalUrlBuilderTest.kt | the tie-break is UNSIGNED byte order: a high UTF-8 byte sorts after every ASCII byte | `canonical_url_builder::tests::the_tie_break_is_unsigned_byte_order_a_high_utf_8_byte_sorts_after_every_ascii_byte` | ported; the Kotlin literals are NFC U+00E9 (checked by hex), written as `\u{00e9}`. UTF-16 order gives the same winner here, so `canonical_url_builder::tests::the_winner_is_the_first_raw_name_in_byte_order_where_utf_16_order_disagrees` pins the byte rule |
| domain/service/CanonicalUrlBuilderTest.kt | a page and a sibling folder sharing a slug do NOT collide: distinct URLs, no issue (ADR-0002) | `canonical_url_builder::tests::a_page_and_a_sibling_folder_sharing_a_slug_do_not_collide_distinct_urls_no_issue_adr_0002` | ported |
| domain/service/CanonicalUrlBuilderTest.kt | a losing folder takes its whole subtree out of path space | `canonical_url_builder::tests::a_losing_folder_takes_its_whole_subtree_out_of_path_space` | ported |
| domain/service/CanonicalUrlBuilderTest.kt | folderUrlPaths: each folder's /docs prefix from its slugified segment chain, overrides honored (ADR-0003) | `canonical_url_builder::tests::folder_url_paths_each_folders_docs_prefix_from_its_slugified_segment_chain_overrides_honored_adr_0003` | ported |
| domain/service/CanonicalUrlBuilderTest.kt | folderUrlPaths: a losing folder and its whole subtree have no URL prefix | `canonical_url_builder::tests::folder_url_paths_a_losing_folder_and_its_whole_subtree_have_no_url_prefix` | ported |
| domain/service/CanonicalUrlBuilderTest.kt | redirect_from values convert through the same construction: strip .md, slugify segments | `canonical_url_builder::tests::redirect_from_values_convert_through_the_same_construction_strip_md_slugify_segments` | ported |
| domain/service/IndexBuilderFixtureTest.kt | golden URL set: the complete fixture page->url map matches §A4 construction | deferred | needs `IndexHarness`, `IndexBuilder`, `LocalContentStore` and the frontmatter reader. The builder half is the extra test `canonical_url_builder::tests::the_demo_docs_fixture_builds_the_golden_canonical_url_set`, which scans `fixtures/demo-docs` with `std::fs`, reads `golden/canonical-urls.tsv` in place and compares the whole map plus the two named rows |
| domain/service/IndexBuilderFixtureTest.kt | every page has a stable id, and byRootedId/byPath/byUrlPath agree | deferred | `byUrlPath.size == pages.size` holds because the builder finds no collision in the fixture. Needs `IndexBuilder` and the id map. The extra fixture test asserts the builder's empty issue list |
| domain/service/IndexBuilderFixtureTest.kt | notes/deeply/nested/folder/treasure.md is nested correctly with the full slugified URL | deferred | needs `IndexBuilder`. The URL is one row of the golden the extra fixture test checks |
| domain/service/IndexBuilderFixtureTest.kt | redirect_from on deploy-guide registers an alias through the same URL construction | deferred | the alias key is `redirectUrlPath("/old/deployment.md")`. Needs `IndexBuilder` and the alias registry (row also under UrlAliasRegistry). The extra fixture test asserts that conversion |
| domain/service/IndexBuilderRescanTest.kt | slug collision: raw-byte-order winner owns the path; loser is id-only with a persisted issue | deferred | needs `IndexHarness`. The builder half, same pages and values (winner url, loser url null, loser slug `a-b`, the issue), is the extra test `canonical_url_builder::tests::the_rescan_collision_tree_keeps_the_loser_slug_and_only_the_winner_url` |
| domain/service/IndexBuilderRescanTest.kt | a page and a sibling folder sharing a slug both resolve: no collision (ADR-0002) | deferred | needs `IndexHarness`. Same tree as the ported `a_page_and_a_sibling_folder_sharing_a_slug_do_not_collide_distinct_urls_no_issue_adr_0002` |
| domain/service/IndexBuilderRescanTest.kt | a slug-only change is a move too: editing frontmatter slug records the old canonical path | deferred | the old and new canonical paths come from the frontmatter slug override. Needs `IndexHarness` and the alias registry |
| domain/service/IndexBuilderRescanTest.kt | redirect_from claiming a live canonical path is refused with a redirect_conflict issue | deferred | the alias path `real` is `redirectUrlPath("/real.md")`. Needs `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from registers and survives a rescan; scalar form is accepted (the §C2 list collapse) | deferred | the alias path `old/guide` is `redirectUrlPath("/old/guide.md")`. Needs `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from onto a path already aliased to a DIFFERENT page names the incumbent's BARE id, not its RootedPageId | deferred | the alias path `shared` is `redirectUrlPath("/shared")`. Needs `IndexHarness` |
| domain/service/IndexBuilderRescanTest.kt | the first page claiming a redirect_from keeps it when another page makes the same claim | deferred | the alias path `shared` is `redirectUrlPath("/shared.md")`. Needs `IndexHarness` |
| domain/service/IndexBuilderMultiRootTest.kt | per-root URL space: identical slugs in two roots BOTH keep their urlPath and emit DISTINCT root-qualified urls (C3) | deferred | asserts both `urlPath`s, the within-root loser's null `urlPath` and the single issue's root (:419-428). Needs `IndexBuilder` over two roots |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard buffered issues on a live history failure and record them once on retry | deferred | asserts the collision winner's url, the loser's null url and the `PathSlugCollision` the retry records (:122-145). Needs `IndexBuilder`, `IndexSourceReader` and the buffering graph |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should record issues from a materialized incomplete scan | deferred | asserts the same urls and issue (:176-184). Needs `IndexSourceReader` and the incomplete-scan store |
| domain/service/IndexIdentityAssignmentsTest.kt | mixed scan identity and alias issues retain their exact persisted order | deferred | the first expected issue is the builder's `PathSlugCollision` from a real rebuild (:317-335). Needs `IndexBuilder` and `IndexIdentityAssignments` |
| domain/service/WritePipelineTest.kt | CREATE confirmation rejects incomplete, buffered, and unavailable evidence | deferred | one fixture check asserts exactly one `PathSlugCollision` for two pages with `slug: same` (:671). Needs `WritePipeline` and `IndexHarness` |
| domain/service/TreeBuilderTest.kt | tree shape golden: types, membership, and field values (incl. url) match | deferred | the golden's folder and page urls come from `folderUrlPaths` and the page assignments. Needs `TreeBuilder` and `IndexHarness` |
| domain/service/TreeBuilderTest.kt | configured folder labels override sidecar titles without changing canonical urls | deferred | asserts a folder url is unchanged by a label. Needs `TreeBuilder` |
| domain/service/TreeBuilderTest.kt | the deeply nested page sits four folders down with its full url | deferred | needs `TreeBuilder`. The folder prefix `notes/deeply/nested/folder` is asserted at the builder by the extra fixture test, the page URL by its golden row |
| domain/service/TreeBuilderTest.kt | folder url is percent-encoded on emit; a collision-loser folder (and its subtree) carries null | deferred | needs `TreeBuilder` and `IndexHarness`. The builder half, same folders and emitted values, is the extra test `canonical_url_builder::tests::the_tree_builder_collision_tree_gives_the_winner_folder_a_url_and_the_loser_subtree_none` |
| domain/service/IndexBuilderCheckpointTest.kt | the checkpoint listener upserts on every publish, with collision losers checkpointed as null | deferred | the checkpointed `a-b` and the loser's null are this builder's url paths for `a b.md` and `a-b.md` (:165-176). Needs `RestartableHarness` and the checkpoint repository |
| nativeTest/domain/service/IndexBuilderNativeTest.kt | rebuild publishes a snapshot with canonical URLs and a rescan after a move records the alias | deferred | asserts `/docs/docs/start` and `/docs/archive/start` (:70, :77). Needs `IndexBuilder`, `LocalContentStore` and the SQLDelight repositories. The Rust tests are already native code |
| frameworks/ktor/RestRedirectTest.kt | redirect_from: a root-qualified alias URL is ONE 301 hop to the canonical URL; the rootless form is a miss | deferred | the alias path comes from `redirectUrlPath`. Needs the REST harness |
| frameworks/ktor/RestRedirectTest.kt | an alias to a collision loser 301s to its /p/{root}/{id} permalink: its one durable URL | deferred | the loser's null url decides the permalink target. Needs the REST harness |
| frameworks/ktor/RestRedirectTest.kt | /browse/{file-path} 302s the exact content-relative file path to the canonical URL | deferred | each `Location` is a page's canonical url (:201-218), including `release-notes-2026` and the percent-encoded Japanese slug. Needs the REST harness |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok.json: a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | deferred | the golden's `url` and the published `/docs/guides/golden-create` (:99-100) come from this builder. Needs `WritePipeline` and the REST harness |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok-unicode.json: a 201 create's url is the slugified urlPath, NOT the raw on-disk path | deferred | the url `/docs/guides/caf%C3%A9-%CF%89` (:120-121) is the slug override `Café Ω` through this builder, then percent-encoded. Needs `WritePipeline` and the REST harness |
| frameworks/ktor/WriteGoldenTest.kt | the 201 identity falls back to the /p/{root}/{id} permalink for a path-space loser (no fabricated /docs/<raw path>) | deferred | the loser's null url (:144) decides the permalink fallback. Needs `WritePipeline` and the REST harness |
| frameworks/ktor/WriteGoldenTest.kt | the 201 resolves by the WRITTEN LOCATION, so a bare id held by another root can never leak its url | deferred | the url `/docs/guides/ours` (:183) comes from this builder. Needs `WritePipeline` and the multi-root REST harness |
| acceptance/ForeverApiGoldenSuite.kt | PB-WRITE-1: the write snapshot corpus (13 tests; raw round-trip, 409/422 split, present-null commit, 201 create id+url + url-divergence, unindexed-create url:null, loser permalink fallback, P5 PUT degrade 202 DTO + C1 create degrade 202 DTO) | deferred | runs the Kotest `WriteGoldenTest` class through `SelectedSuite` and requires at least 13 tests (:230); four of them have rows above. The suite wrapper belongs to the acceptance harness |
| frameworks/ktor/RestRoutingTest.kt | by-path resolves canonical AND alias paths; the alias response carries the CURRENT canonical url | deferred | the canonical url and the alias path `old/deployment` come from this builder. Needs the REST harness |
| frameworks/ktor/RestRoutingTest.kt | a slug-collision loser keeps url=null yet stays reachable at the bare /p/{id} (serves the shell) | deferred | the loser's null url. Needs the REST harness |
| frameworks/ktor/WriteRouteCreateTest.kt | a supplied slug drives the filename and the canonical url/slug | deferred | the created page's url and slug come from this builder on the next rebuild. Needs `WritePipeline` and the REST harness |
| frameworks/ktor/WriteRouteCreateTest.kt | a create colliding on canonical slug is 409 slug_conflict, writes nothing, and does not displace the owner | deferred | the owner's URL `foo` comes from its frontmatter slug override; the 409 is `WritePipeline`'s decision over it. Needs `WritePipeline` and the REST harness |
| frameworks/ktor/WriteRouteCreateTest.kt | a new folder slug-colliding with an existing folder is 409 slug_conflict and keeps the owner's URLs | deferred | `WritePipeline.kt:303` walks `folderUrlPaths`, and the owner's by-path URL `foo/old` comes from this builder. Needs `WritePipeline` and the REST harness |
| frameworks/ktor/WriteRouteCreateTest.kt | a create whose URL is owned by an existing redirect_from alias is 409 slug_conflict | deferred | the alias `bar` is `redirectUrlPath("bar")`. Needs `WritePipeline` and the REST harness (row also under UrlAliasRegistry) |
| frameworks/ktor/WriteRouteCreateTest.kt | two concurrent creates in case-variant folders (same folder URL, different files) yield exactly one 201 and one conflict | deferred | `Foo` and `foo` slug to one folder segment, which `WritePipeline.kt:303` reads from `folderUrlPaths` once the first create is published; the 409 is the pipeline's decision. Needs `WritePipeline` and the REST harness |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | create SlugConflict: a canonical-slug collision is 409 slug_conflict, writes nothing - same as local | deferred | same owner URL from a frontmatter slug as the local case. Needs the hybrid object store and the REST harness |
| domain/service/IndexCollaboratorAuthorityTest.kt | passive schema | not applicable | names `CanonicalUrlBuilder$Result` as the JVM type of `SourceScan.urls` (:1680, :1703, :1810). Checks the Kotlin class shape, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `CanonicalUrlBuilder.kt` (:4412). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `CanonicalUrlBuilder` and its five nested classes (:4508-4511). Checks the Kotlin source tree, not behavior |

Left out, because the builder's value only feeds the asserted one or serves as a fixture:
`IndexIdentityAssignmentsTest.kt` "direct helper: identity issues are persisted before immediate ordered append" seeds a
hand-built `PathSlugCollision` (:374-386) and builds an empty `CanonicalUrlBuilder.Result` as a fixture (:395);
`SqlDelightIdMapRepositoryTest.kt` (:522, :604) stores hand-built issues (rows in `ledger/domain/repository.md`);
`RestRoutingTest.kt` "a folder's URL prefix stays out of by-path space (ADR-0003: landing views are client-rendered)"
asserts a by-path 404 and a shell 200 that hold whatever the folder's URL is; `WriteRouteCreateTest.kt` "a POST creates a
page at the §A4 path with composed frontmatter + body; 201 + content_hash + ETag" asserts the on-disk file name, which the
create route composes without this builder; `MultiRootRuntimeTest.kt` "tree display names are optional labels and never
replace root url segments" asserts the root segment, not a slug; `ReadAuthzRouteTest.kt` "an enforced READ_ONLY agent
receives the same Markdown source through ID, by-path, and canonical URLs" asserts the served bytes;
`ApplyDispositionTest.kt` :72 and `ProposalServiceTest.kt` "apply of a CREATE claims APPLYING + drives the
writer; each create-reachable WriteOutcome maps to its terminal" map a stubbed `SlugConflict`; the `IndexBuilderRescanTest`
move-alias tests and every other `IndexBuilder`, route, REST or MCP golden test that asserts a page `url` incidentally
(their subject is move detection, a route or a wire DTO, ported with that unit); `WritePipelineTest.kt` "a slug change is
rejected; a redirect_from change is rejected; an id change is rejected" and `WriteRouteTest.kt` "a slug change is 422
slug_change_unsupported; a redirect_from change is 422 redirect_from_change_unsupported" (edit classification, which
never calls this builder); `FrontmatterExtractionTest.kt` :34 (the frontmatter reader). `HeadingSlugger` tests are in
`ledger/domain/render.md`.

### Rust-only tests for CanonicalUrlBuilder

Expected values from the compiled Kotlin `CanonicalUrlBuilder` on OpenJDK 25 (the classes under the native-desktop
worktree's `server/build/classes/kotlin/main`, built from a source identical to this branch's `CanonicalUrlBuilder.kt`,
`HeadingSlugger.kt`, `content/` and `IdentityIssue.kt`), unless the row names the Kotlin test whose values it repeats:

- `canonical_url_builder::tests::the_winner_is_the_first_raw_name_in_byte_order_where_utf_16_order_disagrees`: raw names
  `q` + U+1F600 and `q` + U+E000, loser first in input order. Seen red with `kt::cmp_utf16` in place of
  `RawByteOrder::compare`; no ported Kotlin test goes red under that change
- `canonical_url_builder::tests::issues_follow_group_order_then_raw_byte_order_and_equal_raw_names_keep_input_order`: the
  issue order (page groups in first-appearance order, losers in raw byte order, folders after pages), a tie on equal raw
  names kept in input order, empty slug overrides (page and `_folder.yaml`) falling back to `page` and `folder`,
  ancestors missing from the folder list, and the `folder_url_paths` order
- `canonical_url_builder::tests::a_repeated_page_path_takes_the_last_slug_and_collides_with_itself`: Kotlin's
  `associate` keeps the last slug for a repeated path, so the two inputs contest one segment and the path loses to itself
- `canonical_url_builder::tests::redirect_values_trim_the_kotlin_whitespace_set_and_strip_md_from_the_leaf_once`: U+3000,
  U+001C and U+001F trim and U+0085 does not; one leading `/` removed; `.md` stripped once and case-sensitively
- `canonical_url_builder::tests::the_rescan_collision_tree_keeps_the_loser_slug_and_only_the_winner_url`: values from
  `IndexBuilderRescanTest`
- `canonical_url_builder::tests::the_tree_builder_collision_tree_gives_the_winner_folder_a_url_and_the_loser_subtree_none`:
  values from `TreeBuilderTest`
- `canonical_url_builder::tests::the_demo_docs_fixture_builds_the_golden_canonical_url_set`: values from
  `golden/canonical-urls.tsv`. It scans the fixture with `std::fs` and reads `slug:` with a line scan of the frontmatter
  block, a stand-in for the frontmatter reader, and first asserts that it found exactly the four overrides the golden's
  header names

Differential, outside the repository: 150,000 generated cases (trees of up to about 15 folders and 8 pages with colliding
names, NFC and NFD raw names, supplementary and U+E000 to U+FFFF raw names, empty and colliding overrides, missing
ancestors, repeated paths, shuffled order, and three `redirect_from` values each) run through this port and through the
compiled Kotlin class, comparing every `build` assignment and issue in order, every `folderUrlPaths` entry in order and
every `redirectUrlPath` result: zero mismatches and zero exceptions. At least 423 of the 65,164 collision issues are
decided differently by UTF-16 order (counted only where kept and loser differ and each raw name is unique in its case),
and the `kt::cmp_utf16` mutant mismatched on 518 cases.

## LinkChecker

Method, so the set can be recomputed: `rg` over both test trees for `LinkChecker`, `LinkReport`, `BrokenLink`,
`BrokenLinkReason`, `UnknownAnchor`, `broken_anchor`, `validate-links`, `validate_links`, `validateLinks`, `.broken` and
`["broken"]`, then every matching Kotest or JUnit block read. Row rule: an assertion reads the checker's report (its
entries, order, wire values or emptiness), directly or as the validate-links response. Kotlin paths are relative to
`server/src/test/kotlin/com/plainbase/` (or `nativeTest`).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/LinkCheckerRootedAnchorTest.kt | a same-page anchor is validated per root: the same id in another root never shadows a broken anchor | `link_checker::tests::a_same_page_anchor_is_validated_per_root_the_same_id_in_another_root_never_shadows_a_broken_anchor` | ported, same pages and expected list; seen red with the anchor memo keyed by bare page id |
| domain/service/LinkCheckerRootedAnchorTest.kt | both roots resolve their own anchor -> nothing broken (the control) | `link_checker::tests::both_roots_resolve_their_own_anchor_nothing_broken_the_control` | ported |
| domain/service/IndexBuilderMultiRootTest.kt | link reports are rooted: identical relative paths in two roots never merge their failures (the codex confirm-round pin) | deferred | Needs `IndexBuilder`, its multi-root world and the Markdown renderer to produce the outcomes. The checker half, over the snapshot those two `guides/g.md` pages render to, is `link_checker::tests::identical_relative_paths_in_two_roots_report_only_the_root_whose_anchor_is_broken` |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE rebuild repairs an incoming broken link and fires its coordination scan | deferred | asserts one broken link before the create and none after (:159, :169). Needs `WritePipeline`, `IndexHarness` and the renderer |
| acceptance/Phase1AcceptanceTest.kt | link gate: zero broken links across the fixture tree EXCEPT the pinned manifest set | deferred | Needs `IndexHarness` over the fixture tree and the renderer. Compares (page path, text, target, wire value) of every report entry, in order, with `golden/known-broken-links.json` read through `KnownBrokenLink`; the port reads that golden in place |
| nativeTest acceptance/Phase1AcceptanceNativeTest.kt | link gate inside the image - zero broken links except the pinned manifest set | deferred | The native tier is dropped; the scenario is the JVM row above |
| frameworks/ktor/ReadGoldenTest.kt | validate-links-broken.json: the PINNED 2-unresolved + 1-broken-anchor gate (master §2.6 acceptance 3) | deferred | Needs the validate-links route (plainbase-http), `GuardedReadFacade` (plainbase-guard) and the REST harness. The response's `broken` list is the report filtered to the page; compares it with `golden/rest/validate-links-broken.json` |
| frameworks/ktor/ReadGoldenTest.kt | validate-links-clean.json: a page whose every link + anchor resolves reports `{broken:[]}` | deferred | Needs the validate-links route, `GuardedReadFacade` and the REST harness. Compares with `golden/rest/validate-links-clean.json` |
| acceptance/ForeverApiGoldenSuite.kt | PB-READ-2: validate_links (broken + clean) + get_page_metadata wire shapes are frozen (3 cases) | deferred | Reruns `ReadGoldenTest`; its rows are above |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `LinkChecker.kt` (:4420). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `LinkChecker`, `LinkChecker.Sweep`, `LinkReport`, `BrokenLink` and the three `BrokenLinkReason` declarations (:4565-4566). Checks the Kotlin source tree, not behavior |

Left out, because no assertion reads the report's content:
- `frameworks/mcp/McpSurfaceTest.kt` "the six read/list/get tools are BYTE-identical to their REST endpoints (same fixture +
  input)" (MCP against REST, one report through two transports), "the tool surface has the seven existing and four
  discussion tools" and "page tools reject missing, non-string, and non-canonical ids with the frozen invalid_page_id
  envelope"; `McpServerEnforcedTest.kt` "READ_ONLY agent: the read tools SUCCEED but propose_change is FORBIDDEN";
  `McpRootPinTest.kt` "get_page_metadata + validate_links honor the same root pin (root=ghost -> invalid_root)".
- `frameworks/ktor/ReadAuthzRouteTest.kt` "enforced: an unauthorized $suffix read DENIES present and absent ALIKE (no
  existence leak)" for `validate-links` (status only) and "routing precedence: GET /{id}/metadata + /{id}/validate-links
  are NOT shadowed by GET /{id}" (asserts the `broken` key is an array).
- `frameworks/ktor/AmbiguousPageIdWireTest.kt` "GET validate-links: an ambiguous id -> 409 ambiguous_page_id naming THIS
  endpoint's retry urls" (the `validate-links` surface at :97): the ambiguous id throws before `check` runs, and it asserts
  the 409 envelope.
- `frameworks/mcp/McpHarness.kt`: a harness that seeds one page with a broken link for `validate_links`; no assertion.
- `nativeTest frameworks/ktor/ReadDtoNativeTest.kt` "the PB-READ-2 response DTOs ENCODE+DECODE round-trip through RestJson
  natively": a hand-built `BrokenLinkDto` (plainbase-protocol), not checker output.
- `acceptance/KnownBrokenLink.kt`: a helper that loads the manifest golden.

Rust-only tests in `link_checker::tests`, no Kotlin counterpart:
- `the_report_keeps_page_then_document_order_and_the_frozen_wire_values`: every outcome kind, emitted-form anchor matching
  (percent-encoded and `/` headings), a bare `#`, a fragment after the first of two `#`, asset and external fragments
  ignored, case-sensitive fragments, and a same-id page in another root. Seen red with the memo keyed by bare page id.
- `every_broken_reason_passes_through_with_its_wire_value`.
- `a_page_outcome_outside_the_snapshot_panics_even_without_a_fragment`: the target is looked up before the fragment is
  read. Seen red with the lookup skipped for a fragment-less URL.
- `a_page_outcome_resolves_within_the_source_pages_root`.

Differential (not a test in the tree): the Rust checker against the compiled Kotlin `LinkChecker` over 20000 generated
snapshots (1-3 roots, the same ids and paths across roots, collision losers, headings with `/`, `#`, `%`, spaces,
combining and supplementary characters, fragments emitted from those headings and raw probes, `#a#b`, bare `#`, URLs with
no `#`, asset and external fragments, every broken reason, and 181 snapshots with a page outcome outside the snapshot),
comparing every report entry in order (root, path, target, text, wire value), `clean`, and the panic message: 0 mismatches.
Lone surrogates are out of scope (a Rust `String` cannot hold one). The same run with the memo keyed by bare page id gives
1214 mismatching snapshots.
