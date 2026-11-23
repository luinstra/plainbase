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
| ProposalServiceTest.kt | proposeEdit resolves target_path from page_id and stores a PENDING row with a computed diff | service/proposal_service::propose_edit_resolves_target_path_from_page_id_and_stores_a_pending_row_with_a_computed_diff | ported in round 6 U5; asserts `unifiedDiff` is non-empty on a `ProposalService` result |
| ProposalServiceTest.kt | the stored diff survives the live page converging on the proposed content (§0.13(i) freeze) | service/proposal_service::the_stored_diff_survives_the_live_page_converging_on_the_proposed_content_0_13_i_freeze | ported in round 6 U5; asserts the stored `diffArtifact` equals the created diff |
| ProposalServiceTest.kt | rebase of a CONFLICTED edit re-pins base+diff over the intervening bytes; proposed_content unchanged; status PENDING | service/proposal_service::rebase_of_a_conflicted_edit_re_pins_base_diff_over_the_intervening_bytes_proposed_content_unchanged_status_pending | ported in round 6 U5; asserts the re-pinned `diffArtifact` equals `unifiedDiff(intervening, proposed)` |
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
| frameworks/ktor/ProposalRouteTest.kt | the happy propose(edit)/list/get/reject round-trip | deferred | asserts `+New.` in the `unified_diff` of the 201 (:65) and of get_change (:76), the same stored diff. Needs `restTest` (`RestHarness`, T3), not ported; `ProposalService` is ported (round 6 U5). The assertion is reproduced on the same base and proposed bytes by the extra test `unified_diff::tests::the_proposal_route_round_trip_edit_diff_shows_the_new_line` |
| frameworks/ktor/ProposalRouteTest.kt | the happy propose(create) path stores a PENDING create proposal over an empty base | deferred | asserts `+# New` at :117. Needs `restTest` (`RestHarness`, T3), not ported; `ProposalService` and `FrontmatterPatcher` are ported. The extra test `unified_diff::tests::the_proposal_route_create_diff_over_an_empty_base_shows_the_new_heading` diffs the request body over the empty base; the route diffs that body after the minted `id:` block is inserted in front, which the asserted line does not depend on. The 201 also needs the patcher to return Patched for that body; the patcher half, on the same body, is the extra test `frontmatter_patcher::tests::the_create_proposal_route_bodies_patch_verbatim` |
| frameworks/ktor/ProposalRouteTest.kt | §0.13(i) freeze-proof: the stored diff survives the live page converging on the proposed content | deferred | asserts `+Converged.` at :250 after the live page converges. The freeze itself is ported (round 6 U5) as `service/proposal_service::the_stored_diff_survives_the_live_page_converging_on_the_proposed_content_0_13_i_freeze`; the route needs `restTest` (`RestHarness`, T3). Only the diff content is reproduced, on the same base and proposed bytes, by the extra test `unified_diff::tests::the_proposal_route_freeze_proof_edit_diff_shows_the_converged_line` |
| frameworks/ktor/ProposalRouteTest.kt | stale_base both branches: a matching base_hash succeeds; an UNPROVEN deletion is 503, a PROVEN one is stale_base | deferred | asserts `+Edited.` at :407. Needs `restTest` (`RestHarness`, T3) and its real retirement adapter; the absence pass and `ProposalService` are ported. The assertion is reproduced on the same base and proposed bytes by the extra test `unified_diff::tests::the_proposal_route_stale_base_edit_diff_shows_the_edited_line` |
| frameworks/ktor/ProposalRouteTest.kt | BOM/CRLF in the source survives verbatim through the proposed_content BLOB (diff well-formed over it) | deferred | asserts `@@ -0,0` at :459, the empty-base header rule. Needs `restTest` (`RestHarness`, T3), not ported; `ProposalService` and `FrontmatterPatcher` are ported. The extra test `unified_diff::tests::the_proposal_route_bom_crlf_create_diff_has_an_empty_base_header` diffs the request body (BOM, CRLF) over the empty base; the route diffs that body after the minted `id:` block is inserted after the BOM, and any non-empty proposed side over an empty base gets the `@@ -0,0` header. The test asserts no stored bytes, but its 201 needs the patcher to return Patched on the BOM and CRLF body; the patcher half, with the exact output from the compiled Kotlin patcher, is the extra test `frontmatter_patcher::tests::the_create_proposal_route_bodies_patch_verbatim` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | MASTER: a COMMIT agent's identical PUT is a 200 direct commit IN-glob and a 202 degrade OUT-of-glob | deferred | asserts a non-empty `unified_diff` on the 202 degrade at :171. The degrade path is ported in `guarded_mutating_facade.rs`. `ProposalService` is ported (round 6 U5). Needs the REST harness (T3). The assertion is reproduced on the same base (`outDoc`) and proposed (`edited`) bytes by the extra test `unified_diff::tests::the_out_of_glob_degrade_edit_diff_is_not_empty` |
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
| domain/service/AdoptionPassTest.kt | dry-run lists exactly the unmaterialized pages and the would-refuse pages, and writes nothing | deferred | asserts the PREVIEW report equals the patcher's own accept/refuse split (`patcherOutcomes`, :805) and the refusal message substring. Round 7 ported `AdoptionPass`. The Kotlin test uses `withHarness` with `LocalContentStore` over a copy of `Fixtures.demoDocs` and the SQLDelight id map on an in-memory driver. The store and id-map adapter are ported. This test is assigned to `tests-absence-adoption` and has yet to be ported. See `## Round 7 AdoptionPass` |
| domain/service/AdoptionPassTest.kt | materialize: 100% of accepted pages patched (single-insertion byte-diff), second run = zero writes | deferred | asserts each materialized page is the patcher's single-point insertion and the refusal message substring. Round 7 ported `AdoptionPass`. The Kotlin test uses `withHarness` with `LocalContentStore` over a copy of `Fixtures.demoDocs` and the SQLDelight id map on an in-memory driver. The store and id-map adapter are ported. This test is assigned to `tests-absence-adoption` and has yet to be ported. See `## Round 7 AdoptionPass` |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids --dry-run lists the unmaterialized and would-refuse pages, prints the caveat, writes nothing | deferred | asserts the printed patcher refusal message at :62. Needs `AdoptCommand` and its adapters. The patcher half, on the same three files, is the extra test `frontmatter_patcher::tests::the_adopt_cli_tree_patches_two_pages_and_refuses_the_quoted_key_one` |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids intent-logs then materializes; a second run reports zero writes | deferred | asserts 2 materialized and 1 refused (the patcher's split) and an `id: ` line in the patched file. Needs `AdoptCommand` and its adapters; the patcher half is the same extra test as above |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | explicit malformed create propose -> 400 invalid_create_content; a no-frontmatter blob is ACCEPTED; an agent-supplied id -> 400 | deferred | the three statuses follow the patcher's Refused, AlreadyPresent and Patched outcomes. Needs the REST harness (T3). Propose is ported in `guarded_proposal_facade.rs`. `ProposalService` is ported (round 6 U5). The patcher half, on the same three proposed contents, is the extra test `frontmatter_patcher::tests::the_create_proposal_route_inputs_refuse_already_present_and_patch` |
| frameworks/ktor/WriteRouteTest.kt | a BOM file and an invalid-UTF-8 file each round-trip byte-identically (RAW proves fidelity) | deferred | the 200 for the invalid-UTF-8 page follows from `readIdValue` over the submitted bytes and the current page (GuardedMutatingFacade.kt:341-343). The current side is the leniently decoded markdown re-encoded, so a strict decode would read the id there but none from the submitted bytes, and the PUT would be a 422. The guarded save path is ported in `guarded_mutating_facade.rs`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteRouteTest.kt | a buffer whose frontmatter id differs from (or removes) the path-param id is 422 id_change_unsupported | deferred | the two 422s and the 200 for the lenient-decode trap (:277-288) follow from `readIdValue` over the submitted bytes and the current page (GuardedMutatingFacade.kt:341-343): a strict decode would read no id from the buffer with the invalid byte and turn that 200 into a 422. The guarded save path is ported in `guarded_mutating_facade.rs`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteRouteTest.kt | a pure-body edit to a non-materialized duplicate page (on-disk id preserved) is 200; changing it is 422 | deferred | the 200 and the 422 follow from `readIdValue` over the submitted bytes and the current page (GuardedMutatingFacade.kt:341-343). The guarded save path is ported in `guarded_mutating_facade.rs`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on the REST harness (T3). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteRouteTest.kt | a byte-identical PUT of a page whose on-disk id is QUOTED is 200, not a false 422 | deferred | the route compares ids through `readIdValue` (comment at :294). The guarded save path is ported in `guarded_mutating_facade.rs`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| domain/service/IndexCollaboratorAuthorityTest.kt | reader direct surface | not applicable | reflects over `IndexBuilder`'s JVM fields against `EXPECTED_INDEX_BUILDER_FIELDS` (:1224), whose `patcher` entry names `FrontmatterPatcher` (:4435). Checks the Kotlin class shape, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | identity helper direct surface | not applicable | reflects over `IndexIdentityAssignments`' JVM constructor and fields, one of which is `FrontmatterPatcher`. Checks the Kotlin class shape, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | dependency public authority exposure | not applicable | scans `FrontmatterPatcher`'s public JVM API for authority types. The Rust public surface takes only bytes and `PageId` |
| domain/service/ApiTokenServiceTest.kt | mint then authenticate resolves to Agent and stamps last-used to the clock | `api_token_service::tests::mint_then_authenticate_resolves_to_agent_and_stamps_last_used_to_the_clock`; plainbase-store `policy_services::mint_then_authenticate_resolves_to_agent_and_stamps_last_used_to_the_clock_on_sqlite` | The domain test retains its fake token table mirroring `ApiTokens.sq`, non-constant-time SHA-256 hasher and fixed minter. The store twin uses `SqlDelightApiTokenRepository` and the real `TokenHasher` and `ApiTokenMinter` from `plainbase-security`, which depends on the domain crate. Both use Kotlin's `ci-bot` label, read-only mode and clock inputs, and check the minted Agent ID and the one-hour last-used stamp. The store suite ports all six scenarios and exercises the SQL active predicate (`revoked_at IS NULL`, `expires_at > :now`) and the epoch-millis round trip. See `ledger/store/sqldelight.md`. |
| domain/service/ApiTokenServiceTest.kt | a wrong secret resolves to Anonymous | `api_token_service::tests::a_wrong_secret_resolves_to_anonymous`; plainbase-store `policy_services::a_wrong_secret_resolves_to_anonymous_on_sqlite` | Domain test retains its fakes. The store twin executes the same scenario with the real SQL token repository, TokenHasher and ApiTokenMinter; see `ledger/store/sqldelight.md`. |
| domain/service/ApiTokenServiceTest.kt | an unknown but well-formed prefix resolves to Anonymous | `api_token_service::tests::an_unknown_but_well_formed_prefix_resolves_to_anonymous`; plainbase-store `policy_services::an_unknown_but_well_formed_prefix_resolves_to_anonymous_on_sqlite` | Domain test retains its fakes. The store twin executes the same scenario with the real SQL token repository, TokenHasher and ApiTokenMinter; see `ledger/store/sqldelight.md`. |
| domain/service/ApiTokenServiceTest.kt | a revoked token resolves to Anonymous | `api_token_service::tests::a_revoked_token_resolves_to_anonymous`; plainbase-store `policy_services::a_revoked_token_resolves_to_anonymous_on_sqlite` | Domain test retains its fakes. The store twin executes the same scenario with the real SQL token repository, TokenHasher and ApiTokenMinter; see `ledger/store/sqldelight.md`. |
| domain/service/ApiTokenServiceTest.kt | an expired token resolves to Anonymous once the clock passes expires_at | `api_token_service::tests::an_expired_token_resolves_to_anonymous_once_the_clock_passes_expires_at`; plainbase-store `policy_services::an_expired_token_resolves_to_anonymous_once_the_clock_passes_expires_at_on_sqlite` | Domain test retains its fakes. The store twin executes the same scenario with the real SQL token repository, TokenHasher and ApiTokenMinter; see `ledger/store/sqldelight.md`. |
| domain/service/ApiTokenServiceTest.kt | authenticate routes success through the conditional update: a lost TOCTOU race yields Anonymous | `api_token_service::tests::authenticate_routes_success_through_the_conditional_update_a_lost_toctou_race_yields_anonymous`; plainbase-store `policy_services::authenticate_routes_success_through_the_conditional_update_a_lost_toctou_race_yields_anonymous_on_sqlite` | Domain test retains its fakes. The store twin executes the same scenario with the real SQL token repository, TokenHasher and ApiTokenMinter; see `ledger/store/sqldelight.md`. |
| domain/service/SecretHygieneTest.kt | mint and authenticate never log the plaintext or the secret segment | `secret_hygiene::mint_and_authenticate_never_log_the_plaintext_or_the_secret_segment` (plainbase-store) | Ported over real SQLite with ApiTokenMinter and TokenHasher, the same ci-bot label, wrong secret and unknown id; boolean Agent/Anonymous assertions verify all three authentication results. Deliberate divergence: deterministic injected minter bytes, whole-secret extraction at the first boundary after `pb_`, and five independent literal format rows. Uses the shared capture (tests/support/log_capture.rs), which records the message and every field of every event and span, with Interest::sometimes() and an extra dispatch guard; the unchanged TRACE probe proves capture is enabled. Restoring the old extraction fails the secrecy assertion before the length and exact-value guards. |
| frameworks/ktor/AdminUserCrudTest.kt | an Admin creates a user (with a role + a one-time reset token), lists, disables, and resets | deferred | HTTP round trip through `GuardedAdminFacade` and the Ktor route harness. The facade is ported in plainbase-guard, the route harness is not (`ledger/guard/ktor.md`) |
| frameworks/ktor/AdminUserCrudTest.kt | a non-Admin (editor) → 403 on admin user CRUD | deferred | the 403 comes from the route guard over `GuardedAdminFacade`, outside this unit |
| frameworks/ktor/AdminUserCrudTest.kt | creating a user with a taken username → 409 username_exists | deferred | the 409 mapping lives in the route and `GuardedAdminFacade`, outside this unit |
| frameworks/ktor/AdminUserCrudTest.kt | an unknown role is rejected without creating the user | deferred | role parsing is in the route, outside this unit |
| frameworks/ktor/AdminUserCrudTest.kt | disabling or resetting a nonexistent user returns 404 | deferred | the 404 mapping is in the route, outside this unit |
| frameworks/ktor/GuardedAdminFacadeTest.kt | a username UNIQUE-constraint violation on insert maps to UsernameExists (not a 500), even past the preflight | deferred | asserts `CreateUserOutcome.UsernameExists`, the outcome type of this unit, but the subject is `GuardedAdminFacade.createUser`, ported in plainbase-guard with this test (`ledger/guard/ktor.md`) |
| frameworks/ktor/GuardedAdminFacadeTest.kt | hashes the placeholder password OUTSIDE the create transaction, so the write lock is not held across argon2 | deferred | subject is `GuardedAdminFacade.createUser` and its transaction runner, ported in plainbase-guard with this test (`ledger/guard/ktor.md`) |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | plainbase-guard `guarded_admin_facade::tests::success_disable_sets_the_flag_and_every_pre_existing_session_fails_authenticate_no_valid_session_survives` | subject is `GuardedAdminFacade.disableUser`, which joins a unit of work (D2). Ported in plainbase-guard on a real SQLite app database (`ledger/guard/ktor.md`) |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | plainbase-guard `guarded_admin_facade::tests::rollback_a_failure_after_set_disabled_leaves_the_user_still_enabled_and_sessions_still_valid_all_or_nothing` | the rollback is the store's transaction (D2) through `GuardedAdminFacade.disableUser`. Ported in plainbase-guard on a real SQLite app database (`ledger/guard/ktor.md`) |
| frameworks/ktor/DisableUserAtomicTest.kt | a non-existent userId returns false without opening a transaction | plainbase-guard `guarded_admin_facade::tests::a_non_existent_user_id_returns_false_without_opening_a_transaction` | subject is `GuardedAdminFacade.disableUser`, ported in plainbase-guard with this test (`ledger/guard/ktor.md`) |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a valid bearer over loopback resolves to Agent with the bound id | deferred | subject is the Ktor extraction seam (`decidePrincipalExtraction`). Needs Ktor and the real minter, hasher and repository |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a wrong-secret bearer over loopback resolves to Anonymous | deferred | same seam as above |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | no bearer resolves to Anonymous - the gate does not fire | deferred | same seam as above. The `ApiTokenService` call is never reached |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a non-pb bearer resolves to Anonymous, not misparsed | deferred | same seam as above |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a pb bearer over a non-secure transport is refused and the secret is never touched | deferred | the refusal is the HTTP seam's decision, made before `authenticate`. Not ported |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | a pb bearer over an allowlisted-proxy-https context is honored | deferred | same seam as above |
| nativeTest/frameworks/ktor/BearerExtractionTest.kt | the real Ktor extraction path resolves a minted bearer over loopback | deferred | Ktor and the real minter and repository. Not ported |
| nativeTest/frameworks/ktor/TokenAntiEnumerationTest.kt | unknown-id and wrong-secret are HTTP-indistinguishable and both run the compare once | deferred | Ktor route harness that counts a wrapped hasher. Only the unknown-id half of the `verify` count is covered at unit level, by `api_token_service::tests::verify_runs_exactly_once_for_an_unknown_id`. The wrong-secret count and the HTTP equality are not ported |
| frameworks/ktor/AuthMatrixTest.kt | an Agent bearer resolves through check(): READ_ONLY agent reads (200) but cannot manage (403) | deferred | the 200 needs the real bearer extraction to resolve the minted token to an agent through `authenticate`. The HTTP route harness (T3) and bearer extraction are still needed. `IndexHarness` (T1) and `PolicyService` (round 6 U6) are ported |
| frameworks/ktor/AuthMatrixTest.kt | a REVOKED Agent bearer is 401 at the route layer: the same token that just read 200 reads 401 after revoke | deferred | the wire form of revoked to `Anonymous` through `authenticate` and `revoke`. The HTTP route harness and bearer extraction are still needed. `IndexHarness` is ported. The service-level revoke case is `api_token_service::tests::a_revoked_token_resolves_to_anonymous` |
| frameworks/ktor/DiscussionRoutesTest.kt | revoked and expired bearer credentials refuse before discussion facade | deferred | a revoked bearer and a bearer minted with `Duration.ZERO` (expired at the mint instant, since expiry is exclusive) both get 401. Needs the multi-root REST harness and the discussion facade, not ported. No ported unit test covers the zero TTL |
| nativeTest/frameworks/cli/MintTokenCommandNativeTest.kt | admin mint-token prints a recoverable token whose plaintext is never persisted | deferred | CLI command, stdout capture and the SQLDelight `api_tokens` table. None ported |
| domain/service/SessionServiceTest.kt | mint then authenticate resolves to Human(builtin, userId) | `session_service::tests::mint_then_authenticate_resolves_to_human_builtin_user_id`; real-SQLite twin `plainbase-store` `auth_services::mint_then_authenticate_resolves_to_human_builtin_user_id_on_sqlite` | ported over the in-test fakes in `setup_service::tests`: the `FakeStore` session table, whose methods mirror `Sessions.sq`, in place of `SqlDelightSessionRepository` on in-memory SQLite; a SHA-256 hasher and a counter minter in place of `TokenHasher` and the CSPRNG `SessionTokenMinter`. Same start instant (epoch millis 1,700,000,000,000), TTLs (7 and 30 days) and clock steps. The SQL predicates and the epoch-millisecond round trip run in the real-SQLite twins, against the store's `sessions` repository |
| domain/service/SessionServiceTest.kt | a revoked session authenticates to null | `session_service::tests::a_revoked_session_authenticates_to_null`; real-SQLite twin `plainbase-store` `auth_services::a_revoked_session_authenticates_to_null_on_sqlite` | ported, same fakes and inputs |
| domain/service/SessionServiceTest.kt | an idle-expired session authenticates to null | `session_service::tests::an_idle_expired_session_authenticates_to_null`; real-SQLite twin `plainbase-store` `auth_services::an_idle_expired_session_authenticates_to_null_on_sqlite` | ported, same fakes, clock at t0 plus 8 days |
| domain/service/SessionServiceTest.kt | an absolute-expired session authenticates to null even when kept active | `session_service::tests::an_absolute_expired_session_authenticates_to_null_even_when_kept_active`; real-SQLite twin `plainbase-store` `auth_services::an_absolute_expired_session_authenticates_to_null_even_when_kept_active_on_sqlite` | ported, same 40 daily authenticates, then t0 plus 31 days |
| domain/service/SessionServiceTest.kt | the DB stores the SHA-256 hash, never the plaintext cookie | `session_service::tests::the_db_stores_the_sha_256_hash_never_the_plaintext_cookie`; real-SQLite twin `plainbase-store` `auth_services::the_db_stores_the_sha_256_hash_never_the_plaintext_cookie_on_sqlite` | ported; the plaintext's UTF-8 bytes (Kotlin `encodeToByteArray`) find no row |
| domain/service/ConcurrentRevokeSessionTest.kt | authenticate routes success through the conditional UPDATE: a lost race yields null | `session_service::tests::authenticate_routes_success_through_the_conditional_update_a_lost_race_yields_null`; real-SQLite twin `plainbase-store` `auth_services::authenticate_routes_success_through_the_conditional_update_a_lost_race_yields_null_on_sqlite` | ported with a `RaceLosingRepo` decorator over the fake session table |
| domain/service/ConcurrentRevokeSessionTest.kt | a real revoke/authenticate race never grants after the revoke commits | `session_service::tests::a_real_revoke_authenticate_race_never_grants_after_the_revoke_commits`; real-SQLite twin `plainbase-store` `auth_services::a_real_revoke_authenticate_race_never_grants_after_the_revoke_commits_on_sqlite` | ported, two real threads and 200 authenticates. The fake's writer lock serializes the revoke and the conditional touch, as SQLite's write lock does. The twin runs the race on real threads over separate pooled connections to one database file; the revoke rarely lands inside the loop, so its deterministic check is the final authenticate |
| domain/service/LoginServiceTest.kt | correct credentials → Success with a minted session (re-read inside the txn still enabled) | `login_service::tests::correct_credentials_success_with_a_minted_session_re_read_inside_the_txn_still_enabled` | ported. The MockK `UserRepository` becomes a `FakeStore` holding the same row; the MockK `PasswordHasher` becomes `ScriptedHasher` (true only for `$argon2id$real`, every call logged); the MockK `SessionService` becomes the real service over the store, since `SessionService` is a concrete struct, so `verify(exactly = 1) { create("u1") }` is the committed session rows equal to `["u1"]` |
| domain/service/LoginServiceTest.kt | disabled between the verify and the txn re-read → Disabled, no session (B2a) | `login_service::tests::disabled_between_the_verify_and_the_txn_re_read_disabled_no_session_b2a` | ported. The held repository answers `find_by_username`; the `Injecting` runner replaces the scope's `users().find_by_id` with the MockK answer for `u1` (D2 section 2). Also asserts the early outcome commits (decision log `[true]`) |
| domain/service/LoginServiceTest.kt | user vanished between the verify and the txn re-read → InvalidCredentials, no session (no existence leak) | `login_service::tests::user_vanished_between_the_verify_and_the_txn_re_read_invalid_credentials_no_session_no_existence_leak` | ported as the row above, with the re-read answering `None` |
| domain/service/LoginServiceTest.kt | wrong password → InvalidCredentials, no session | `login_service::tests::wrong_password_invalid_credentials_no_session` | ported. MockK's strict repository had no `findById` answer, so the Kotlin test also proves no re-read ran; here that is `begins == 0` |
| domain/service/LoginServiceTest.kt | a disabled user → Disabled, and the dummy hash is still verified (timing parity) | `login_service::tests::a_disabled_user_disabled_and_the_dummy_hash_is_still_verified_timing_parity` | ported; `verify(exactly = 1)` on the dummy is the verify log equal to `[dummy]`, plus `begins == 0` |
| domain/service/LoginServiceTest.kt | an unknown user → InvalidCredentials, and the dummy hash is verified exactly once (anti-enumeration) | `login_service::tests::an_unknown_user_invalid_credentials_and_the_dummy_hash_is_verified_exactly_once_anti_enumeration` | ported, same as the row above over an empty store |
| domain/service/SetupServiceTest.kt | bootstrap creates a user + a builtin ADMIN grant and marks the token used | `setup_service::tests::bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used`; real-SQLite twin `plainbase-store` `auth_services::bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used_on_sqlite` | ported over `FakeStore` (its four tables mirror `Users.sq`, `SubjectRole.sq`, `SetupTokens.sq`, `Sessions.sq`) in place of in-memory SQLite, `FakeArgon2` in place of `Argon2PasswordHasher(memoryKb = 256, iterations = 1)`, and the real `UuidV7IdProvider`. Same assertions; like Kotlin, none reads `used_at` |
| domain/service/SetupServiceTest.kt | a second consume of the same token fails: single-use | `setup_service::tests::a_second_consume_of_the_same_token_fails_single_use`; real-SQLite twin `plainbase-store` `auth_services::a_second_consume_of_the_same_token_fails_single_use_on_sqlite` | ported |
| domain/service/SetupServiceTest.kt | a bootstrap consume with an already-taken username → UsernameExists (409), NOT a 500, and the token is not burned | `setup_service::tests::a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned`; real-SQLite twin `plainbase-store` `d2_rollback::a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned_on_sqlite` | ported. A body works on a copy of the store that replaces it only on commit, so the rollback is real; seen red when the fake commits every body, and when the duplicate is mapped to `Ok` inside the body. Also asserts the decision log `[true, false, true]`. The twin runs the same steps over the SQL repositories on a database file (`ledger/store/sqldelight.md`) |
| domain/service/SetupServiceTest.kt | consumeBootstrap REJECTS a RESET token: no cross-purpose privilege escalation to a new ADMIN | `setup_service::tests::consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin`; real-SQLite twin `plainbase-store` `auth_services::consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin_on_sqlite` | ported |
| domain/service/SetupServiceTest.kt | consumeReset REJECTS a BOOTSTRAP token: purpose-bound symmetry can't regress | `setup_service::tests::consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress`; real-SQLite twin `plainbase-store` `auth_services::consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress_on_sqlite` | ported |
| domain/service/SetupServiceTest.kt | the argon2 hash is NOT run for a bogus/cross-purpose token, but IS for a valid one (fix E) | `setup_service::tests::the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e`; real-SQLite twin `plainbase-store` `auth_services::the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e_on_sqlite` | ported; `FakeArgon2` counts hashes, as `CountingPasswordHasher` does |
| domain/service/SetupServiceTest.kt | a concurrent double-consume of one token admits exactly one (atomic markUsed + txn) | `setup_service::tests::a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn`; real-SQLite twin `plainbase-store` `auth_services::a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn_on_sqlite` | ported, two real threads. The fake runs one transaction at a time, as `BEGIN IMMEDIATE` does, and refuses a bare call only on the thread holding the transaction, as the store will |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword revokes ALL of the user's sessions; a wrong current password leaves them intact | `setup_service::tests::change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact`; real-SQLite twin `plainbase-store` `auth_services::change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact_on_sqlite` | ported over the same fakes |
| domain/service/RevokeAllOnPasswordChangeTest.kt | consumeReset revokes ALL of the user's sessions | `setup_service::tests::consume_reset_revokes_all_of_the_users_sessions`; real-SQLite twin `plainbase-store` `auth_services::consume_reset_revokes_all_of_the_users_sessions_on_sqlite` | ported |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword rolls BOTH writes back when revoke fails: the old hash + the old sessions survive (B2b) | `setup_service::tests::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b`; real-SQLite twin `plainbase-store` `d2_rollback::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b_on_sqlite` | ported. Kotlin gives the failing `SetupService` a `SessionService` over a throwing repository; under the unit of work the joined revoke reaches only the scope, so `Injecting` fails the scope's `sessions().revoke_all_for_user` (D2 section 2). `shouldThrow<RuntimeException>` is the `Err` with the injected message. Seen red when the fake commits every body. Also asserts the decision log `[true, false]` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a user deleted between the verify and the txn body → UserNotFound, no rows mutated (B2b) | `setup_service::tests::a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b`; real-SQLite twin `plainbase-store` `auth_services::a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b_on_sqlite` | ported. One call counter spans both reads: the held `HeldUsers` answers the first, the `Injecting` scope the second, each returning the row only on call 1, as Kotlin's `takeIf { calls == 1 }` |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a concurrent password change committed before the txn body → WrongCurrentPassword, the newer hash survives (B2b drift) | `setup_service::tests::a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift`; real-SQLite twin `plainbase-store` `auth_services::a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift_on_sqlite` | ported. The racing reset runs inside the held repository's first `find_by_id`, after its read, as Kotlin's `also` block does. Also asserts the drift outcome commits (decision log `[true, true, true]`) |
| domain/service/LoginRaceDisableTest.kt | a disable+revoke committed during the verify window leaves NO valid session for the user | `login_service::tests::a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user`; real-SQLite twin `plainbase-store` `d2_rollback::a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite` | ported with `std::thread::scope` and two `Barrier`s in place of the `CountDownLatch`es; only the first `verify` parks, as the latches let later calls through. The adversary is `in_transaction` over the store with `set_disabled` and `revoke_all_for_user_in` through the scope. Seen red with the in-transaction disabled check removed |
| domain/service/LoginRaceDisableTest.kt | a password change+revoke committed during the verify window leaves NO valid session for the user | `login_service::tests::a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user`; real-SQLite twin `plainbase-store` `d2_rollback::a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite` | ported as the row above; the adversary is `change_password` over a separate fixture with its own hasher. Seen red with the in-transaction hash-drift guard removed |
| domain/service/AuthSecretHygieneTest.kt | mint + consume + login never log the setup token or the session cookie plaintext | `auth_services::mint_consume_and_login_never_log_the_setup_token_or_the_session_cookie_plaintext_on_sqlite` (plainbase-store) | Ported over real SQLite with the production setup and session wiring. The shared capture (`tests/support/log_capture.rs`) records every event and span at every level with its message and every field, the Rust counterpart of the formatted message; a setup token logged as a structured field in the mint path and a cookie logged in the authenticate message each fail it |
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
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | plainbase-guard `guarded_admin_facade::tests::success_disable_sets_the_flag_and_every_pre_existing_session_fails_authenticate_no_valid_session_survives` | besides the facade row above, asserts `SessionService.authenticate` after `revoke_all_for_user_in` joined the disable transaction. Ported in plainbase-guard over real SQLite with the real `SessionService`, `authenticate` assertions included (`ledger/guard/ktor.md`) |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | plainbase-guard `guarded_admin_facade::tests::rollback_a_failure_after_set_disabled_leaves_the_user_still_enabled_and_sessions_still_valid_all_or_nothing` | besides the facade row above, asserts `authenticate` still grants after the rolled-back revoke. Ported in plainbase-guard over real SQLite, that assertion included (`ledger/guard/ktor.md`). The same rollback shape for `change_password` is ported as `setup_service::tests::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b` |
| frameworks/ktor/AdminUserCrudTest.kt | an Admin creates a user (with a role + a one-time reset token), lists, disables, and resets | deferred | besides the facade row above, the created user's `reset_token` and the reset's 200 come from `mint_reset_token`. Needs the route harness; `GuardedAdminFacade` is ported in plainbase-guard |
| frameworks/ktor/AdminUserCrudTest.kt | disabling or resetting a nonexistent user returns 404 | deferred | besides the facade row above, the reset 404 is `mint_reset_token` returning `None`. Needs the route harness; `GuardedAdminFacade` is ported in plainbase-guard |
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
| frameworks/config/DirectCommitGlobConfigTest.kt | the RETARGET pin: a colon-bearing MAIN glob stays a MAIN glob even once a root of that name exists | deferred | asserts the `root` and `matches` of the globs `ConfigValuePolicy.agentDirectCommitGlobs` builds from a loaded HOCON file. Needs `ConfigLoader`, not ported; `ConfigValuePolicy` is ported in `plainbase-config`, and `ledger/config/config.md` tracks the row there. The matcher half is the colon-literal test above |
| frameworks/config/DirectCommitGlobConfigTest.kt | a PRE-C4 config (globs list only, no block) loads to the identical CommitGlob set, every entry rooted at main | deferred | asserts `root` and `matches` on globs built by the config loader. Needs `ConfigLoader`, not ported; `ConfigValuePolicy` is ported in `plainbase-config` |
| frameworks/config/DirectCommitGlobConfigTest.kt | the per-root BLOCK is the ONLY way to grant an extra root, and it is opt-in | deferred | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | roots.docs alone is a complete primary grant source rather than an empty legacy fallback | deferred | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | the env var still overrides the primary root's file list and leaves an EXTRAS-only block intact (the LEGAL combination) | deferred | same as above, plus the environment override |
| frameworks/config/DirectCommitGlobConfigTest.kt | the SAME config WITHOUT roots.docs loads, with the env var as the primary root's list (the refusal is about the conflict) | deferred | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | `globs` + `roots.docs` together REFUSE at boot, naming BOTH keys - never a union, never a silent winner | not applicable | the refusal and its message come from `ConfigDecoder.mainDirectCommitGlobs` before any pattern is parsed |
| frameworks/config/DirectCommitGlobConfigTest.kt | the ENV VAR + `roots.docs` together ALSO refuse - the env var is a THIRD spelling of the same one key | not applicable | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | an UNKNOWN root key in the block refuses at boot, naming the key | not applicable | the refusal is `ConfigDecoder.buildDirectCommitGlobsByRoot`'s, not `CommitGlob`'s |
| frameworks/config/DirectCommitGlobConfigTest.kt | an ILLEGAL-SLUG block key refuses with the parseRoot message | not applicable | same as above |
| frameworks/config/DirectCommitGlobConfigTest.kt | a direct-commit glob on a NON-editable root WARNS - the editable gate denies first, so it can grant nothing | not applicable | not a domain subject: the warning text is `ConfigValuePolicy.editableGlobWarnings`, reached through `ConfigBootInspector.rootsWarnings`; deferred in `ledger/config/config.md` |
| frameworks/config/DirectCommitGlobConfigTest.kt | the same warning covers a non-editable MAIN - whose globs live in their OWN key, not the by-root block | not applicable | same as above |
| frameworks/config/PlainbaseConfigTest.kt | a malformed PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS entry fails fast at load naming the bad pattern | deferred | the message is `CommitGlob.parse`'s, raised through `ConfigDecoder.requireParseableGlobs`. Needs `ConfigLoader`. The parse half (a `..` pattern is named in the message) is `agent_direct_commit_decision::tests::a_blank_empty_or_empty_interior_segment_glob_is_rejected_naming_the_pattern` |
| frameworks/config/PlainbaseConfigTest.kt | auth mode precedes CIDRs, which precede main direct-commit globs | deferred | its third assertion is the exact `CommitGlob.parse` message `agentDirectCommit glob must not contain a '.' or '..' segment: 'bad/../glob'`, raised through `ConfigDecoder.requireParseableGlobs` once the mode and CIDRs are valid. Needs `ConfigLoader`; the ordering is the loader's. The message format is the `DotSegment` variant's, pinned exactly by `agent_direct_commit_decision::tests::parse_rejections_carry_the_kotlin_messages` (on `./`) |
| frameworks/config/PlainbaseConfigTest.kt | valid agentDirectCommit.globs survive load and parse to CommitGlobs via the accessor | deferred | asserts `matches` on a glob built by `ConfigValuePolicy`. Needs `ConfigLoader`, not ported; `ConfigValuePolicy` is ported in `plainbase-config` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | MASTER: a COMMIT agent's identical PUT is a 200 direct commit IN-glob and a 202 degrade OUT-of-glob | deferred | the 200 and the 202 follow from `agentWriteDecision` (GuardedMutatingFacade.kt:201). The guarded save path is ported in `guarded_mutating_facade.rs`. `ProposalService` is ported (round 6 U5). The decision half is `agent_direct_commit_decision::tests::agent_write_decision_commit_in_glob_direct_commit_everything_else_degrade_to_proposal`. The unified-diff row for this test is above. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | mode gate first: a PROPOSE agent on an IN-glob path STILL degrades (the glob is a COMMIT capability) | deferred | same harness as MASTER; the decision half is the same truth-table test |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | READ_ONLY agent → 403 + a DENIED EDIT@"proposal" audit row; no proposal, disk unchanged | deferred | the decision degrades, then the proposal's policy check denies. The degrade path is ported in `guarded_mutating_facade.rs`. `PolicyService` is ported (round 6 U6). Needs the REST harness (T3) |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | default [] globs: EVERY agent write - even a COMMIT - degrades (202); disk unchanged | deferred | same harness as MASTER; the empty-globs arm is in the truth-table test. The Kotlin name has em dashes where this row has hyphens |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | revoked COMMIT token in-glob: agentModeFor → null fail-safe DEGRADES, the propose-gate then denies → 403 | not applicable | a null mode makes the facade build the degrade itself (GuardedMutatingFacade.kt:198-199) without calling `agentWriteDecision` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | a Human EDITOR PUT is still a 200 direct write (a Human is NEVER glob-checked) | not applicable | a Human never reaches the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a PROPOSE agent POST /pages DEGRADES to a create-proposal (202); NO page created; an allowed CREATE@"proposal" audit | deferred | Needs the REST harness (T3). The guarded create decision and `ProposalService` are ported. |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a COMMIT agent OUT-of-glob POST /pages DEGRADES (202); NO page created; a PENDING create-proposal | deferred | Needs the REST harness (T3). The guarded create downgrade and `ProposalService` are ported. |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a COMMIT agent IN-glob (docs/**) POST /pages is a 201 direct create | deferred | Needs the REST harness (T3). The guarded direct create path is ported. |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a COMMIT agent under the DEFAULT empty globs DEGRADES (202); NO page created | deferred | Needs the REST harness (T3). The guarded create decision and `ProposalService` are ported. |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a READ_ONLY agent POST /pages is 403 (the degrade's inner checkCreate denies); NO page, NO proposal | deferred | Needs the REST harness (T3). The ported create decision downgrades to the guarded proposal gate, where `PolicyService` denies the request. |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a Human EDITOR POST /pages is STILL a 201 (a Human is NEVER glob-checked) | not applicable | a Human never reaches the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | git-attribution: an in-glob COMMIT agent's direct commit is git-attributed to the AGENT (author == committer), not 'Plainbase' | not applicable | the glob only routes the write to the direct path; the assertion is the git identity the facade passes |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | missing-page COMMIT → 404 page_not_found DIRECT (not a StaleBase degrade); no proposal; an EDIT@id audit row | not applicable | an unknown id takes the `IdResolution.None` arm (GuardedMutatingFacade.kt:174-177), which answers before the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | tombstoned-id COMMIT → the frozen 409 page_deleted, never 404: ONE write vocabulary regardless of principal | not applicable | the 409 comes from `goneOrNotFound`, which both arms that reach it (GuardedMutatingFacade.kt:174-177, :179-191) call before the decision |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | PUT-path stale_base 400: a COMMIT agent out-of-glob whose base_hash no longer matches disk → 400 stale_base; no proposal | deferred | the decision degrades the out-of-glob write, then `ProposalService` refuses the stale base. The degrade path is ported in `guarded_mutating_facade.rs`. `ProposalService` is ported (round 6 U5). Needs the REST harness (T3) |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | 6a - ADMIN-Human approving an OUT-of-glob proposal applies cleanly (the apply is never glob-checked) | not applicable | the apply never reaches the decision. The Kotlin name has an em dash where this row has a hyphen |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | 6b - an off-mode AGENT approver direct-applies an OUT-of-glob proposal: page updates, APPLIED, no phantom, no 500 | not applicable | same as above |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-degrade: an out-of-glob COMMIT agent POST /pages is a 202 + proposal_id (NOT 403); a PENDING create-proposal exists | deferred | Needs the REST harness (T3). The guarded create downgrade and `ProposalService` are ported. The decision half is `agent_direct_commit_decision::tests::agent_write_decision_commit_in_glob_direct_commit_everything_else_degrade_to_proposal`. |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-degrade: a READ_ONLY agent POST /pages is 403 (the degrade's inner checkCreate denies); NO proposal stored | deferred | Needs the REST harness (T3). The ported create decision downgrades to the guarded proposal gate, where `PolicyService` denies the request. |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | approved OUT-of-glob create LANDS (the PROPOSAL_APPLY bypass); + an off-mode AGENT approver still lands (keys on WriteOrigin, not principal) | deferred | its `as CreateOutcome.DegradedToProposal` casts need `agentWriteDecision` to degrade a COMMIT agent's out-of-glob create and a PROPOSE agent's create; the asserted subject is the apply. The guarded create downgrade and bypass, guarded approval and `ProposalService` are ported. Needs the create-apply harness |
| frameworks/ktor/CreateApplyDifferentialTest.kt | `a ${type ?: "legacy"} direct POST-create and degrade->approve create produce byte-identical on-disk bytes`, for `legacy` and `Reference` (2) | deferred | flow B asserts the 202 of an out-of-glob COMMIT agent's POST /pages (:98), the degrade `agentWriteDecision` chooses; the asserted subject is byte identity across the two flows. The guarded direct create and downgrade, guarded approval and `ProposalService` are ported. The REST harness and page-create and proposal-apply routes are still needed. `LocalContentStore` is ported |
| frameworks/ktor/RootPolicyAuthzMatrixTest.kt | 7. a COMMIT agent: the PRIMARY's glob does NOT authorize an extra root; the same pattern under the extra's key DOES | deferred | the 202 and the 200 follow from the root filter in `agentWriteDecision`. The guarded save path is ported in `guarded_mutating_facade.rs`. Needs the multi-root REST harness. The decision half, on the same pattern, root and path, is `agent_direct_commit_decision::tests::a_glob_authorizes_only_the_root_whose_key_declared_it` |
| nativeTest/frameworks/ktor/AgentDirectCommitNativeTest.kt | an in-glob agent COMMIT direct-commits natively | deferred | asserts the 200 of an in-glob COMMIT PUT under the image. Needs the native REST wiring and Ktor. The Rust decision is native code under `cargo test` already |
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `AgentDirectCommitDecision.kt` (:4410) and `DiscussionSyncState.kt` (:4416). Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `AgentWriteDecision`, its two subtypes, `CommitGlob` and its companion (:4499-4501), and `RootSync`, its two subtypes and `DiscussionSyncState` (:4536-4537). Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service non-class declaration inventory | not applicable | `EXPECTED_SERVICE_NON_CLASS_DECLARATIONS` also names `fun agentWriteDecision` (:4463). Checks the Kotlin source tree, not behavior |
| domain/service/DiscussionUnsyncedTest.kt | an unsynced page discussion count is refused before reading marker files | deferred | The T2 fixture combining the ported `SyncedDiscussionIndex`, `JdbcDiscussionRows` and `LocalDiscussionStore` is unported for this case. `synced_discussion_index::tests::an_unsynced_count_is_refused_before_any_row_or_store_call` checks `DiscussionReadFailed` with reason `unsynced`, zero row-count and store-read calls, and that the root stays unsynced over fakes. Kotlin also checks that the collection directory was never created. See the `DiscussionFullReads and SyncedDiscussionIndex` section. |
| domain/service/DiscussionUnsyncedTest.kt | a direct publish of a failed read throws without publish failed | deferred | asserts `isUnsynced` is false after a failed `publish`. `SyncedDiscussionIndex` is ported; the fixture needs `DiscussionDb`, `JdbcDiscussionRows` (`plainbase-store`) and `LocalDiscussionStore` (`plainbase-fs`), T2 |
| domain/service/DiscussionUnsyncedTest.kt | a page count database failure enters unsynced and surfaces as a discussion read failure | deferred | `SyncedDiscussionIndex`, `JdbcDiscussionRows` and `LocalDiscussionStore` are ported. The T2 integration case still needs the `DbFaults` SQLite read-failure fixture. Kotlin asserts the `DiscussionReadFailed` root and that `isUnsynced` turns true. `synced_discussion_index::tests::a_page_count_failure_enters_unsynced_with_its_text_and_keeps_the_cause` injects a row-count failure over fakes and checks the typed `DiscussionReadFailed`, its root and cause, and the transition to unsynced. |
| domain/service/DiscussionUnsyncedTest.kt | a non scope root is refused by the discussion index | deferred | asserts the message `not a discussion root: archive`, which is `DiscussionSyncState`'s, raised through `SyncedDiscussionIndex.publish`, and that no row was written. `SyncedDiscussionIndex` is ported; the fixture needs `JdbcDiscussionRows` (`plainbase-store`) and `LocalDiscussionStore` (`plainbase-fs`), T2. The message half is `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call` |
| domain/service/DiscussionUnsyncedTest.kt | an unreadable database serves facts and lists from the files | deferred | asserts `isUnsynced` turns true. `DiscussionReads` is ported; needs `withDiscussionIndexFixtureAndDbPath` (`LocalDiscussionStore`, `plainbase-fs`; `DiscussionDb`, `plainbase-store`) and `DbFaults` (T2). Fake halves in the "Round 6 U2 DiscussionReads" section |
| domain/service/DiscussionUnsyncedTest.kt | a comment write failure during running recovery keeps the root unsynced | deferred | asserts `isUnsynced` across a recovery. Needs `DiscussionReparseExecutor` and `DiscussionWorld` |
| domain/service/DiscussionUnsyncedTest.kt | enters during a pending timer start one recovery | deferred | two `enter` calls run the attached callback twice and the executor schedules once; asserts `isUnsynced` is false after recovery. Needs `DiscussionReparseExecutor` and `DiscussionWorld`. The callback-on-every-enter half is `discussion_sync_state::tests::enter_runs_the_callback_after_publishing_and_outside_every_lock` |
| domain/service/DiscussionUnsyncedTest.kt | a successful apply resets the recovery backoff | deferred | asserts `isUnsynced` stays true. Needs `DiscussionReparseExecutor` and `DiscussionWorld` |
| domain/service/DiscussionWriterTest.kt | a post-write publish failure turns the root unsynced once | deferred | asserts `current` is `Unsynced` at generation 1. `SyncedDiscussionIndex` and `DiscussionWriter` are ported; needs the fixture's `LocalDiscussionStore` (`plainbase-fs`), `DiscussionDb` and `JdbcDiscussionRows` (`plainbase-store`) and the test harness `DbFaults` (T2) |
| domain/service/DiscussionWriterTest.kt | an interrupted post-write publish keeps the committed result and interrupt flag | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/AnchorPrecomputeTest.kt | cancelled marker permit clears running work without scheduling a retry | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/AnchorPrecomputeTest.kt | a discussions db match cache write unsyncs its root | deferred | asserts `isUnsynced` turns true. `AnchorPrecompute` (round 6 U4), `IndexHarness` (T1) and `JdbcDiscussionRows` are ported. The Kotlin fixture overrides the row adapter's `writing` to throw. This test is assigned to `tests-discussion-reads-writer` and has yet to be ported. See `## Round 6 U4` |
| domain/service/AnchorPrecomputeTest.kt | a page deferred by an unsynced root is retried after recovery | deferred | asserts `clearIf` of the current `Unsynced` generation returns true. `AnchorPrecompute` (round 6 U4), `IndexHarness` (T1) and the discussion adapters are ported. This test is assigned to `tests-index-build` and has yet to be ported. The `clearIf` half is `discussion_sync_state::tests::clear_if_clears_only_the_unsynced_generation_it_names` |
| domain/service/AnchorPrecomputeTest.kt | recovery uses the current page snapshot after an unsynced full pass | deferred | asserts `clearIf` of the current `Unsynced` generation returns true. `AnchorPrecompute` (round 6 U4), `IndexBuilder` (round 6 U8), `IndexHarness` (T1) and the discussion adapters are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/AnchorPrecomputeTest.kt | publication and reindex exclude disabled scope even with seeded derived rows | deferred | asserts `scopeRoots` of `DiscussionSyncState(emptyList())` is empty, then `AnchorPrecompute` behavior. `AnchorPrecompute` (round 6 U4), `IndexHarness` (T1) and the discussion adapters are ported. This test is assigned to `tests-index-build` and has yet to be ported. The empty-scope half is in `discussion_sync_state::tests::every_scope_root_starts_synced_at_generation_zero_in_the_given_order` |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache read failure enters unsynced and still serves the file backed match | deferred | asserts `isUnsynced` turns true. Needs `AnchorMatches` and `DbFaults`. Round 7 has since ported `AnchorMatches`, so it no longer blocks this row (Round 7 discussion internals). |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache store failure still serves the computed match | deferred | same as above |
| domain/service/DiscussionAnchorMatchesTest.kt | a non scope root is refused by the anchor matcher | `anchor_matches::tests::a_non_scope_root_is_refused_by_the_anchor_matcher` | ported in round 7 (Round 7 discussion internals). Asserts the message `not a discussion root: archive`, which is `DiscussionSyncState`'s, raised by the `current` call at AnchorMatches.kt:46 before any page read. The message half is `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call` |
| domain/service/DiscussionPageResolverTest.kt | a non scope root is refused | deferred | asserts the message `not a discussion root: archive`, which is `DiscussionSyncState`'s, raised by the `current` call at DiscussionPageResolver.kt:28. `DiscussionPageResolver` has since been ported, and this test with it: `discussion_page_resolver::tests::a_non_scope_root_is_refused` (its row is further down). It runs in `AbsenceWorld` (T1, DiscussionPageResolverTest.kt:100, :141-142) but reads only its `availability` and `idMap`; `RootAvailability`, `AbsenceClassifier` and the `MemIdMap` fake are ported. The message half is `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call` |
| frameworks/discussion/DiscussionReadsTest.kt | projection callback failures do not mark a synced root unsynced or retry file reads | deferred | asserts `isUnsynced` stays false. `DiscussionReads` is ported; needs `DiscussionWorld` (T2). Fake half: `discussion_reads::tests::an_accepts_failure_returns_unchanged_without_entering_unsynced_or_reading_files` |
| frameworks/discussion/DiscussionReadsTest.kt | a rows query failure still enters file fallback | deferred | asserts `isUnsynced` turns true. `DiscussionReads` is ported; needs `DiscussionWorld` (T2). Fake half: `discussion_reads::tests::a_root_rows_failure_enters_unsynced_with_its_text_and_lists_from_the_files` |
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
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted JDBC reader acquisition stops indexed queries before file fallback | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted anchor marker permit stops before cache work | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionBootTest.kt | a boot step failure unsyncs only that root | deferred | asserts one root's `Unsynced` cause and the other's `Synced(0)`. Needs `DiscussionBoot` |
| frameworks/discussion/DiscussionBootTest.kt | an interrupted reparse stops boot without marking the root unsynced | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionBootTest.kt | a symlinked collection is unsynced across delete and restart | deferred | Kotlin checks the `Unsynced` cause `symlink` and `DiscussionReadFailed` from `rootDiscussions` before and after deleting and reopening the DB. `LocalDiscussionStore` and the restore and reconciliation helpers of `DiscussionBoot` are ported. The full boot orchestration and `BootWorld` restart fixture (T2) are still needed. `discussion_reads::tests::a_failed_symlinked_or_lost_visit_is_never_served` checks the list failure over a fake symlinked visit. |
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

The Rust-only differential tests below pin private Kotlin regexes in
`server/src/main/kotlin/com/plainbase/domain/service/FrontmatterPatcher.kt`. Each checks JVM acceptance
and captures against `tests/fixtures/regex/frontmatter-regex.tsv` and asserts its exact row count.
The shared reader and regeneration/reduction instructions are in `src/regex_oracle.rs`; paths are
relative to `server-rs/crates/plainbase-domain`.

| Rust test in frontmatter_patcher.rs | Kotlin regex | Rows |
| --- | --- | --- |
| `jvm_regex_id_key` | `FrontmatterPatcher.ID_KEY_LINE` | 2377 |
| `jvm_regex_id_value` | `FrontmatterPatcher.ID_VALUE_LINE` | 2377 |

No Kotlin counterpart. Added in the validator fix round for the decode fix and the hunk-merge boundary:

- `unified_diff::tests::a_surrogate_sequence_decodes_to_one_replacement_so_the_lines_match`
- `unified_diff::tests::a_truncated_surrogate_prefix_is_one_replacement_and_no_final_newline`
- `unified_diff::tests::seven_unchanged_lines_between_changes_start_two_hunks`
- `unified_diff::tests::six_unchanged_lines_between_changes_merge_into_one_hunk`

The id-provider exact-byte tests were Rust-only tests backed by a kotlin-stdlib 2.4.20 `Uuid.generateV7` JVM oracle,
not Kotlin suite tests. Each scenario used a fresh generator state and fixed clock/random bytes. Their dispositions
after the library replacement are:

| Former Rust test in `uuid_v7_id_provider::tests` | disposition |
| --- | --- |
| `the_generator_mints_what_kotlin_mints_for_the_same_clock_and_bytes` | not applicable: owner ruling 2026-11-12, library UUIDv7 |
| `a_clock_before_1970_mints_what_kotlin_mints` | not applicable: owner ruling 2026-11-12, library UUIDv7 |
| `a_clock_past_48_bits_keeps_its_low_bits_as_kotlin_does` | not applicable: owner ruling 2026-11-12, library UUIDv7 |
| `a_lost_compare_and_set_re_reads_the_state_and_the_clock_as_kotlin_does` | not applicable: owner ruling 2026-11-12, library UUIDv7 |
| `a_timestamp_in_the_sign_bit_still_counts_up_as_kotlin_does` | not applicable: owner ruling 2026-11-12, library UUIDv7 |

The library uses a 42-bit counter spanning rand_a and part of rand_b instead of Kotlin's 12-bit rand_a counter,
changing the within-millisecond bit layout and advancing the timestamp on 42-bit rather than 12-bit overflow.
Pre-epoch clock values are clamped to zero for the library's unsigned Unix timestamp, yielding valid v7 ids instead
of Kotlin's fresh-state version-0 ids. The hand-written compare-and-set loop and entropy adapter were deleted;
`every_random_bit_the_generator_reads_varies` tested that deleted adapter and is removed. The Kotlin wrapper tests
in the main table remain unchanged. Replacement and retained generator tests:

- `uuid_v7_id_provider::tests::injected_clock_mints_ordered_v7_ids_with_matching_timestamp_prefix`: 10,000 ids at each
  of epoch zero, a fixed millisecond, and the next millisecond; every id is version 7 with the RFC variant, strictly
  increasing, and stamped with the injected clock. Red when `Timestamp::from_unix` receives seconds shifted by one
- `uuid_v7_id_provider::tests::a_clock_step_back_keeps_ids_strictly_increasing`
- `uuid_v7_id_provider::tests::a_clock_before_1970_still_mints_valid_ordered_v7_ids`
- `uuid_v7_id_provider::tests::concurrent_mints_from_one_state_never_repeat`
- `uuid_v7_id_provider::tests::the_production_generator_stamps_the_wall_clock`

Added with the `FrontmatterPatcher` port. Their expected values come from running the compiled Kotlin `FrontmatterPatcher`
on the same bytes:

- `frontmatter_patcher::tests::the_golden_fixture_directory_holds_exactly_the_ported_cases`: Kotlin builds its golden tests
  from the directory listing; this keeps the 38 hand-listed Rust cases equal to it
- `frontmatter_patcher::tests::each_refusal_carries_the_kotlin_message`
- `frontmatter_patcher::tests::the_encoding_check_runs_before_the_size_bound`
- `frontmatter_patcher::tests::the_strict_decode_refuses_what_the_jdk_decoder_reports`
- `frontmatter_patcher::tests::read_id_value_skips_a_line_that_java_dot_does_not_match` (all seven inputs re-run through
  the compiled Kotlin `readIdValue` in the MINOR sweep, same results; red when U+0085 leaves the Java line terminators)
- `frontmatter_patcher::tests::a_tab_after_an_exempt_indicator_or_before_a_quoted_value_is_not_plain`: the two tab arms of
  `is_plain_scalar` (after an exempt `-`, and in the leading separation before a quote), with `-x` as the accepted control
- `frontmatter_patcher::tests::the_post_check_skips_an_id_line_that_java_dot_does_not_match`: the U+0085 rule on the
  post-check's `ID_KEY_LINE` path, which `patch` cannot reach (the mapping check refuses NEL first); Kotlin's internal
  `postCheckHolds` returns true for it and false for the control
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
| domain/service/PageRootResolverResolveTest.kt | One always names a durable claimant: resolve(One).root in rootsHoldingId(id) | service/page_root_resolver::one_always_names_a_durable_claimant_resolve_one_root_in_roots_holding_id_id | ported in round 6 U5; asserts the `IdResolution.One` root |
| domain/service/PageRootResolverResolveTest.kt | no claimant -> None | service/page_root_resolver::no_claimant_none | ported in round 6 U5; asserts `IdResolution.None` |
| domain/service/PageRootResolverResolveTest.kt | COUNT is unconditional: two durable claimants -> Ambiguous, ranked in D7 order (never collapsed by a snapshot) | service/page_root_resolver::count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot | ported in round 6 U5; asserts the `IdResolution.Ambiguous` candidates in rank order |
| domain/service/PageRootResolverResolveTest.kt | an UNREGISTERED claimant is filtered out (detached root) | service/page_root_resolver::an_unregistered_claimant_is_filtered_out_detached_root | ported in round 6 U5; asserts the `IdResolution` root |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a DETACHED pin is None even when it durably binds the id | service/page_root_resolver::resolve_pinned_a_detached_pin_is_none_even_when_it_durably_binds_the_id | ported in round 6 U5; asserts `IdResolution.None` |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a REGISTERED pin that holds no live binding is None (fail-CLOSED, never a re-resolve) | service/page_root_resolver::resolve_pinned_a_registered_pin_that_holds_no_live_binding_is_none_fail_closed_never_a_re_resolve | ported in round 6 U5; asserts `IdResolution.None` |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a registered pin holding a LIVE binding is One(pin) | service/page_root_resolver::resolve_pinned_a_registered_pin_holding_a_live_binding_is_one_pin | ported in round 6 U5; asserts `IdResolution.One` |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | ${surface.label}: an ambiguous id -> 409 ambiguous_page_id naming THIS endpoint's retry urls | deferred | Needs the REST routes and the `AmbiguousPageId` funnel, not ported. Asserts the 409 body built from the candidates |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | the AGENT PUT of an ambiguous id -> 409 - a separate facade arm from the human PUT, so it is pinned separately | deferred | Needs the REST PUT route. The agent PUT arm of the guarded save path is ported in `guarded_mutating_facade.rs`. Asserts the 409 |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | POST /changes edit of an ambiguous id -> 409 naming the BODY field, with NO retry url | deferred | Needs the proposal route, not ported. Asserts the 409 with no retry url |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | bare permalink /p/{id} of an ambiguous LIVE id -> 300 + one Link per candidate (rank order) | deferred | Needs the permalink route, not ported. Asserts the 300 `Link` list |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | bare permalink /p/{id} of an ambiguous RETIRED id -> 300 (the tombstone disambiguation) | deferred | Needs the permalink route, not ported. Asserts the 300 answer |
| frameworks/ktor/BareArmFailClosedTest.kt | R31: a SINGLE registered tombstone (no live) -> bare /p 410, bare REST read 404, bare propose StaleBase | deferred | Needs the bare-arm routes. Propose is ported in `guarded_proposal_facade.rs`. The real resolver over a registered tombstone answers `IdResolution.None`, and the test asserts the route answers |
| frameworks/ktor/BareArmFailClosedTest.kt | R31: TWO registered tombstones (no live) -> bare /p 300 disambiguating WHICH tombstone, D7 rank order | deferred | Needs the permalink route, not ported. The real resolver answers `IdResolution.None` for the purely-retired id, and the test asserts the 300 candidate order the route builds from the tombstones |
| frameworks/ktor/BareArmFailClosedTest.kt | R20/R21/R22/R22b: live in notes + a registered tombstone in main -> the fail-closed MIXED arms | deferred | Needs the bare-arm routes, not ported. The real resolver answers `IdResolution.Ambiguous` with the retired flag, and the test asserts the 300 and 409 answers, including the candidate rank order |
| frameworks/ktor/MarkdownRouteTest.kt | a permalink loser maps a second-read ambiguity to permalink 300 links | deferred | Needs the permalink route, not ported. Stubs a thrown `AmbiguousPageId` and asserts the 300 answer |
| nativeTest/frameworks/cli/ForceRetireCommandNativeTest.kt | force-retire un-wedges the id - a fresh resolver over the same file reads it as gone | deferred | Needs `ForceRetire` and the id map in the native image, not ported. Asserts `IdResolution.None` from the resolver |
| nativeTest/frameworks/sqldelight/DualRootIdentitySurvivalTest.kt | a cross-root duplicate id survives displacement and reclaim in-image | plainbase-store `sql_delight_id_map_repository::tests::a_cross_root_duplicate_id_survives_displacement_and_reclaim_in_image` | Ported in the store crate over the real identity map adapter and `PageRootResolver`; asserts `IdResolution::Ambiguous` with a retired candidate. See `ledger/store/sqldelight.md` |
| domain/service/DiscussionUnsyncedTest.kt | an unsynced page discussion count is refused before reading marker files | deferred | `SyncedDiscussionIndex`, `JdbcDiscussionRows` (`plainbase-store`) and `LocalDiscussionStore` (`plainbase-fs`) are ported. The T2 discussion world is still needed for this test, assigned to `tests-discussion-reparse`. Asserts a thrown `DiscussionReadFailed`. |
| domain/service/DiscussionUnsyncedTest.kt | a page count database failure enters unsynced and surfaces as a discussion read failure | deferred | `SyncedDiscussionIndex`, `JdbcDiscussionRows` (`plainbase-store`) and `LocalDiscussionStore` (`plainbase-fs`) are ported. The T2 integration test still needs the `DbFaults` SQLite read-failure fixture and is assigned to `tests-discussion-reparse`. Asserts a thrown `DiscussionReadFailed`. |
| domain/service/DiscussionUnsyncedTest.kt | a failed detail read throws | deferred | `DiscussionReads` is ported; needs `withDiscussionIndexFixture` (`LocalDiscussionStore`, `plainbase-fs`; `JdbcDiscussionRows`, `plainbase-store`), T2. Asserts a thrown `DiscussionReadFailed`. Fake half: `discussion_reads::tests::a_failed_detail_listing_is_a_discussion_read_failure` |
| domain/service/DiscussionUnsyncedTest.kt | a failed or partial visit is never served | deferred | `DiscussionReads` is ported; needs `withDiscussionIndexFixture`, T2. Asserts a thrown `DiscussionReadFailed`. Fake half: `discussion_reads::tests::a_failed_symlinked_or_lost_visit_is_never_served` |
| domain/service/DiscussionUnsyncedTest.kt | a symlinked marker is rejected during a page listing | deferred | `DiscussionReads` is ported; needs `withDiscussionIndexFixture` and a real symlink, T2. Asserts a thrown `DiscussionReadFailed`. Fake half: `discussion_reads::tests::a_marker_read_error_inside_a_page_visit_is_a_read_failure_or_a_lost_root` |
| domain/service/DiscussionUnsyncedTest.kt | a marker read failure does not hide an unknown page | deferred | `DiscussionReads` is ported; needs `withDiscussionIndexFixture`, T2. Asserts a thrown `DiscussionReadFailed` and its message `discussion read failed for root docs: marker failed`. Fake half: `discussion_reads::tests::a_marker_failure_inside_a_page_visit_stops_the_walk_and_skips_the_full_reads` |
| domain/service/DiscussionAnchorMatchesTest.kt | a failed marker read in a match throws | `anchor_matches::tests::a_failed_marker_read_in_a_match_throws` | ported in round 7 (Round 7 discussion internals). Asserts a thrown `DiscussionReadFailed` and its message |
| frameworks/discussion/DiscussionReadsTest.kt | detail refuses a second selected-read change | deferred | `DiscussionReads` is ported; needs `DiscussionWorld` (T2). Asserts a thrown `DiscussionReadFailed` (:307) |
| frameworks/discussion/DiscussionBootTest.kt | a symlinked collection is unsynced across delete and restart | deferred | `DiscussionReads` and the restore and reconcile helpers in `DiscussionBoot` (`plainbase-store`) are ported. The test still needs `DiscussionBoot.run` orchestration and `BootWorld` (T2) and is assigned to `boot-run`. Asserts a thrown `DiscussionReadFailed` from `rootDiscussions` (:203). |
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
asserted value comes out of the registry's `find`, `all` or constructor load. `IndexBuilder` is ported; the remaining
blockers are real-adapter fixtures (T1), the REST harness (T3) or the SQLDelight adapter (`plainbase-store`).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/IndexPublicationStateTest.kt | should publish updated content without an obsolete plural observation read | deferred | asserts `graph.aliases.find(old-slug)` is the updated page (:95) after a rebuild's move alias. Needs `IndexBuilder` and the SQLDelight repositories. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexPublicationStateTest.kt | should propagate required singular observation failure and recover on retry | deferred | asserts `graph.aliases.all()` equals the pre-failure snapshot after a failed rebuild (:114, :127, value equality) and `find(old-slug)` after the retry (:147). Needs `IndexBuilder`. The registry half (a held snapshot is not changed by a later write) is the extra test `url_alias_registry::tests::a_snapshot_taken_before_a_write_is_not_changed_by_it`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderFixtureTest.kt | redirect_from on deploy-guide registers an alias through the same URL construction | deferred | asserts `harness.registry.find(old/deployment)` is the deploy guide (:75). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | move alias: re-index after a move records old path -> id; a second move collapses the chain | deferred | asserts `harness.registry.all()` with `shouldContainExactly` after each move (:94, :100). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | a move alias never displaces a new live canonical that claims the vacated path | deferred | asserts `harness.registry.find(docs/start)` is null (:125). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | a slug-only change is a move too: editing frontmatter slug records the old canonical path | deferred | asserts `harness.registry.find(guide)` (:229). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | live canonical shadows an alias: the alias is dropped and a redirect_conflict issue persisted | deferred | asserts `find(docs/start)` before (:243) and after (:251) the shadow sweep that calls `dropShadowed`. The registry half is the extra test `url_alias_registry::tests::drop_shadowed_removes_the_hit_and_keeps_the_order_of_the_rest`. `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | redirect_from claiming a live canonical path is refused with a redirect_conflict issue | deferred | asserts `harness.registry.find(real)` is null (:267). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | redirect_from registers and survives a rescan; scalar form is accepted (the §C2 list collapse) | deferred | asserts `harness.registry.find(old/guide)` before and after a rescan (:281, :283). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | redirect_from onto a path already aliased to a DIFFERENT page names the incumbent's BARE id, not its RootedPageId | deferred | asserts `harness.registry.find(shared)` keeps the incumbent (:300, :308). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | the first page claiming a redirect_from keeps it when another page makes the same claim | deferred | asserts `harness.registry.find(shared)` (:325). `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderMultiRootTest.kt | R19: a cross-root 'move' records NO alias - a bare-id cross-root move is undecidable (per-root identity, C5) | deferred | asserts `world.aliasRegistry.find` is null in both roots (:460, :461). Needs `IndexBuilder` and the SQLDelight repositories. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | R19: a SAME-root move still records its alias in that root's namespace | deferred | asserts `world.aliasRegistry.find(extra, notes/origin)` (:479). Needs `IndexBuilder`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | the rooted checkpoint closes a down-time SAME-root move: the first rebuild aliases from the persisted (root, url) | deferred | asserts `world.aliasRegistry.find(extra, notes/origin)` (:498). Needs `IndexBuilder` and the rusqlite checkpoint adapter (the port is ported, `repository/page_checkpoint_repository.rs`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderCheckpointTest.kt | a MATERIALIZED page moved while the server was down records its alias from the checkpoint; the old URL 301s | deferred | the restarted process builds a fresh registry over the same database; the 301 and its `Location` (:96-98) come from that registry's `find`. Needs `IndexBuilder`, the restartable harness and the REST module. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1), and a Ktor test application (T3). |
| nativeTest/domain/service/IndexBuilderNativeTest.kt | rebuild publishes a snapshot with canonical URLs and a rescan after a move records the alias | deferred | asserts `registry.find(docs/start)` is not null (:78). `IndexBuilder` (round 6 U8) is ported. The Kotlin test builds its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer` and the SQLDelight repositories). The Rust testkit provides the corresponding store, renderer and repositories (T1). This test is assigned to `tests-index-build` and has yet to be ported. |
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
| frameworks/ktor/WriteRouteCreateTest.kt | a create whose URL is owned by an existing redirect_from alias is 409 slug_conflict | deferred | the 409 needs `WritePipeline.kt:341`'s `find` to return the alias target, and the by-path 200 at :844-846 comes from `find`. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |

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

The registry documentation now states that rebuilds register aliases and remove shadowed aliases,
matching `register` and `drop_shadowed`; the immutable-holder comment is reflowed. These are prose
corrections, with no change to publication or repository calls.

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
| RequireDistinctIdsTest.kt | IndexBuilder: a plan with ONE id for TWO pages throws BEFORE anything is bound - the id_map is untouched | deferred | Asserts the thrown check and the untouched id_map. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| RequireDistinctIdsTest.kt | AdoptionPass: the SAME plan throws on the arm that makes it durable - no bind, no file rewritten | deferred | `DistinctIdsWorld` uses `LocalContentStore` over a temp tree and the SQLDelight id map. Both adapters are ported. This test is assigned to `tests-absence-adoption` and has yet to be ported. Pinned over fakes by the Rust-only `adoption_pass::tests::adoption_pass_the_same_plan_throws_on_the_arm_that_makes_it_durable_no_bind_no_file_rewritten`, which asserts the returned check, no bind and no CAS call. See `## Round 7 AdoptionPass` |
| RequireDistinctIdsTest.kt | the CONTROL: the same corpus with a HONEST id provider binds both pages, distinctly | deferred | Asserts two distinct ids and two bindings. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| RequireDistinctIdsTest.kt | R14: the SAME id in two DIFFERENT roots passes - a cross-root duplicate is legal per-root | `page_identity_service::tests::r14_the_same_id_in_two_different_roots_passes_a_cross_root_duplicate_is_legal_per_root` | ported, same two entries; asserts `Ok(())`, the Kotlin "no throw" |
| RequireDistinctIdsTest.kt | R14: the SAME id twice in ONE root still throws, naming ONE id for SEVERAL pages | `page_identity_service::tests::r14_the_same_id_twice_in_one_root_still_throws_naming_one_id_for_several_pages` | ported; asserts the returned `Err` and that its message contains the substring the Kotlin `shouldContain` checks |
| IndexIdentityAssignmentsTest.kt | registered but unscanned root keeps its incumbent and reassigns a competing claim | deferred | Needs `IndexBuilder` (U8; the test drives `builder.rebuild()`) and its graph's real adapters, `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories (T1); `IndexIdentityAssignments` itself is ported (U3). Asserts the `DuplicateId` that `resolve` returns. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexIdentityAssignmentsTest.kt | pre-pass id-map loser keeps its duplicate issue while binds replay in order | deferred | Needs `IndexBuilder` (U8; the test drives `builder.rebuild()`) and its graph's real adapters, `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories (T1); `IndexIdentityAssignments` itself is ported (U3). Asserts the `DuplicateId` order. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexIdentityAssignmentsTest.kt | later bind refusal leaves earlier durable effects and the old publication holder | deferred | Needs `IndexBuilder` (U8; the test drives `builder.rebuild()`) and its graph's real adapters, `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories (T1); `IndexIdentityAssignments` itself is ported (U3). Asserts the `DuplicateId` recorded before the refusal. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexIdentityAssignmentsTest.kt | mixed scan identity and alias issues retain their exact persisted order | deferred | Needs `IndexBuilder` (U8; the test drives `builder.rebuild()`) and its graph's real adapters, `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories (T1); `IndexIdentityAssignments` itself is ported (U3). Asserts the persisted `IdentityIssue` order. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexIdentityAssignmentsTest.kt | direct helper: identity issues are persisted before immediate ordered append | `index_identity_assignments::tests::direct_helper_identity_issues_are_persisted_before_immediate_ordered_append` | ported in U3 over a recording decorator on `MemIdMap`; see `## Round 6 U3` in `service.md`. Asserts the persisted `DuplicateId` values |
| AdoptionPassTest.kt | materialize: 100% of accepted pages patched (single-insertion byte-diff), second run = zero writes | deferred | Asserts every page's `FRONTMATTER` source from `resolve`. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver), which the testkit provides (T1) |
| AdoptionPassTest.kt | duplicate-id fixture: the previously-bound path keeps the id, the copy is reassigned and the issue persisted | deferred | Asserts the `Source.MINTED` copy and its `DuplicateId`. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver) and uses `livePathOf` (`frameworks/ktor`), which the testkit provides (T1) |
| AdoptionPassTest.kt | a MATERIALIZED page moved out keeps its id; the id-less newcomer at the vacated path does not inherit it | deferred | Asserts the `FRONTMATTER` source of the moved page. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver), which the testkit provides (T1) |
| AdoptionPassTest.kt | a page already carrying a valid frontmatter id is honored and bound as materialized | deferred | Asserts the `FRONTMATTER` source. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver), which the testkit provides (T1) |
| AdoptionPassTest.kt | cross-root duplicate: the higher-ranked root keeps its own id AND the lower-ranked owner keeps theirs (no contest) | deferred | Asserts the `FRONTMATTER` source of the winner. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withTwoRoots` (its `withHarness` plus a second temp tree through `LocalContentStore`), which the testkit provides (T1) |
| AdoptionPassTest.kt | a page's id_map-only claim in another root is honored - a cross-root duplicate is not a contest | deferred | Asserts the `ID_MAP` source. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withTwoRoots` (its `withHarness` plus a second temp tree through `LocalContentStore`), which the testkit provides (T1) |
| AdoptionPassTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | Asserts the `ID_MAP` source and the `DuplicateId` `keptPath`. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withTwoRoots` (its `withHarness` plus a second temp tree through `LocalContentStore`), which the testkit provides (T1) |
| AdoptionPassTest.kt | a page keeps its frontmatter id even when its stale id_map row names an id another root just claimed | deferred | Asserts the `FRONTMATTER` source. Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withTwoRoots` (its `withHarness` plus a second temp tree through `LocalContentStore`), which the testkit provides (T1) |
| IndexBuilderRescanTest.kt | a pasted copy does NOT take an UNMATERIALIZED page's id: the previously-bound path keeps it (master plan 5.2) | deferred | Asserts the single persisted `DuplicateId` and the `DuplicateId` count. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| IndexBuilderRescanTest.kt | two files swapping ids: the claimant reassigns and the abandoned id is RETIRED, not handed over | deferred | Asserts the persisted `DuplicateId`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| IndexBuilderMultiRootTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | Asserts the persisted `DuplicateId`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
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
| AdoptionPassTest.kt | two files swapping ids: adopt reassigns the claimant and does not resolve an id its own bind will refuse | deferred | The gate answer it depends on is `is_owner`'s different-id row (`binding_visibility::tests::is_owner_a_witnessed_file_carrying_a_different_id_is_re_identification_the_incumbent_still_owns_the_old_id`, ported). Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver), which the testkit provides (T1) |
| AdoptionPassTest.kt | a visible duplicate cannot displace a hidden materialized incumbent and reinclude restores it | deferred | The gate answer it depends on is the ineligible arm of `is_live` (`binding_visibility::tests::an_ineligible_incumbent_remains_an_identity_owner_but_is_not_supersedable`, ported). Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` and a `LocalContentStore` with a membership policy, which the testkit provides (T1) |
| AdoptionPassTest.kt | a configured root this pass has no source for is untouched - the claimant keeps its own id, no contest | deferred | The gate answer it depends on is the unscanned-root arm of `is_live` (`binding_visibility::tests::unscanned_but_registered_root_always_an_untouchable_live_owner`, ported). Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver), which the testkit provides (T1) |
| AdoptionPassTest.kt | PREVIEW over a same-id page in a sourceless root persists NOTHING - no bind, no row, no issue | deferred | The gate answer it depends on is the unscanned-root arm of `is_live` (`binding_visibility::tests::unscanned_but_registered_root_always_an_untouchable_live_owner`, ported). Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver), which the testkit provides (T1) |
| AdoptionPassTest.kt | a binding under an UNREGISTERED root coexists with the live main claim - no supersede, no issue (detached, D2) | deferred | The gate answer it depends on is the detached arm of `is_live` (`binding_visibility::tests::unregistered_root_detached_not_an_owner_at_all_d2_the_boot_warn_is_its_visibility`, ported). Round 7 has since ported `AdoptionPass`, so it no longer blocks this row; the test runs on AdoptionPassTest's `withHarness` over real adapters (`LocalContentStore` over a copy of `Fixtures.demoDocs`, the SQLDelight id map on an in-memory driver), which the testkit provides (T1) |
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
| frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass (one dynamic test per renderable row of `golden/link-resolution.tsv`) | `plainbase_markdown::renderer_tests::link_bridge_row_row_no_link_renders_as_outcome_class` | Unchanged 32 renderable frozen rows read in place, same outcomes and href/src/escaping assertions. Kotlin skips empty and raw-space targets. Details in `ledger/markdown/markdown.md`. |
| frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | `plainbase_markdown::renderer_tests::reference_destinations_remain_inert_and_escaped_without_changing_source_markers` | RED no broken-link class for pointy definition containing <. Removed angle delimiters from its fixture so CommonMark accepts it; all original Kotlin assertions retained. Details in `ledger/markdown/markdown.md`. |
| acceptance/ForeverApiGoldenSuite.kt | PB-LINK-1: the link-resolution golden corpus (34 rows + corpus-size pin) | deferred | Runs the Kotest `LinkResolutionGoldenTest` class through `SelectedSuite` and requires at least 35 tests (:212). The Rust walks the 34 rows in link_resolver::row_row_no_link_expected_outcome_expected_url_or_hint and pins the count in link_resolver::the_golden_corpus_is_fully_transcribed_34_rows. The suite wrapper belongs to the acceptance harness |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` names `LinkResolver.kt` (:4421). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` names `LinkResolver`, `LinkResolver.LinkContext` and `LinkResolver.Companion` (:4567-4568). Checks the Kotlin source tree, not behavior |

The SLUG half of `ContractSmokeSpikeTest.kt` has its row in `ledger/domain/render.md`. Tests that observe this resolver
only through the renderer or the link checker (`SanitizationTest.kt`, `CalloutsTaskListsTest.kt`, `SourceRangesTest.kt`,
`native: CalloutsTaskListsNativeTest.kt`, `ReadGoldenTest.kt` validate-links, the `Phase1AcceptanceTest.kt` link gate and
its native twin) have their rows in `ledger/domain/model.md`.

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
| domain/service/IndexBuilderFixtureTest.kt | golden URL set: the complete fixture page->url map matches §A4 construction | deferred | The builder half is the extra test `canonical_url_builder::tests::the_demo_docs_fixture_builds_the_golden_canonical_url_set`, which scans `fixtures/demo-docs` with `std::fs`, reads `golden/canonical-urls.tsv` in place and compares the whole map plus the two named rows. `IndexBuilder` (round 6 U8), `IndexHarness` (T1), `LocalContentStore` and the frontmatter reader are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderFixtureTest.kt | every page has a stable id, and byRootedId/byPath/byUrlPath agree | deferred | `byUrlPath.size == pages.size` holds because the builder finds no collision in the fixture. Needs `IndexBuilder` and the id map. The extra fixture test asserts the builder's empty issue list. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | notes/deeply/nested/folder/treasure.md is nested correctly with the full slugified URL | deferred | needs `IndexBuilder`. The URL is one row of the golden the extra fixture test checks. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | redirect_from on deploy-guide registers an alias through the same URL construction | deferred | the alias key is `redirectUrlPath("/old/deployment.md")`. Needs `IndexBuilder` and the alias registry (row also under UrlAliasRegistry). The extra fixture test asserts that conversion. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderRescanTest.kt | slug collision: raw-byte-order winner owns the path; loser is id-only with a persisted issue | deferred | This test is assigned to `tests-index-build` and has yet to be ported. The builder half, same pages and values (winner url, loser url null, loser slug `a-b`, the issue), is the extra test `canonical_url_builder::tests::the_rescan_collision_tree_keeps_the_loser_slug_and_only_the_winner_url` |
| domain/service/IndexBuilderRescanTest.kt | a page and a sibling folder sharing a slug both resolve: no collision (ADR-0002) | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Same tree as the ported `a_page_and_a_sibling_folder_sharing_a_slug_do_not_collide_distinct_urls_no_issue_adr_0002` |
| domain/service/IndexBuilderRescanTest.kt | a slug-only change is a move too: editing frontmatter slug records the old canonical path | deferred | the old and new canonical paths come from the frontmatter slug override. `IndexHarness` and the alias registry are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | redirect_from claiming a live canonical path is refused with a redirect_conflict issue | deferred | the alias path `real` is `redirectUrlPath("/real.md")`. `IndexHarness` is ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | redirect_from registers and survives a rescan; scalar form is accepted (the §C2 list collapse) | deferred | the alias path `old/guide` is `redirectUrlPath("/old/guide.md")`. `IndexHarness` is ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | redirect_from onto a path already aliased to a DIFFERENT page names the incumbent's BARE id, not its RootedPageId | deferred | the alias path `shared` is `redirectUrlPath("/shared")`. `IndexHarness` is ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderRescanTest.kt | the first page claiming a redirect_from keeps it when another page makes the same claim | deferred | the alias path `shared` is `redirectUrlPath("/shared.md")`. `IndexHarness` is ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexBuilderMultiRootTest.kt | per-root URL space: identical slugs in two roots BOTH keep their urlPath and emit DISTINCT root-qualified urls (C3) | deferred | asserts both `urlPath`s, the within-root loser's null `urlPath` and the single issue's root (:419-428). Needs `IndexBuilder` over two roots. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard buffered issues on a live history failure and record them once on retry | deferred | asserts the collision winner's url, the loser's null url and the `PathSlugCollision` the retry records (:122-145). `IndexSourceReader` (round 6 U3) and `IndexBuilder` (round 6 U8) are ported. The Kotlin buffering graph uses `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories. The Rust testkit provides the corresponding adapters (T1). This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should record issues from a materialized incomplete scan | deferred | asserts the same urls and issue (:176-184). `IndexSourceReader` (round 6 U3) and `IndexBuilder` (round 6 U8) are ported. The Kotlin buffering graph uses `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories. The Rust testkit provides the corresponding adapters (T1). This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/IndexIdentityAssignmentsTest.kt | mixed scan identity and alias issues retain their exact persisted order | deferred | the first expected issue is the builder's `PathSlugCollision` from a real rebuild (:317-335). Needs `IndexBuilder` (U8; the test drives `builder.rebuild()`) and its graph's real adapters, `LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader` and the SQLDelight repositories (T1); `IndexIdentityAssignments` itself is ported (U3). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/WritePipelineTest.kt | CREATE confirmation rejects incomplete, buffered, and unavailable evidence | deferred | one fixture check asserts exactly one `PathSlugCollision` for two pages with `slug: same` (:671). `WritePipeline` (round 6 U9) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-write-search-db` and has yet to be ported. |
| domain/service/TreeBuilderTest.kt | tree shape golden: types, membership, and field values (incl. url) match | deferred | the golden's folder and page urls come from `folderUrlPaths` and the page assignments. `IndexHarness` is ported. This test is assigned to `tests-index-build` and has yet to be ported. Tree half: `tree_builder::tests::the_demo_docs_tree_matches_the_tree_shape_golden` (row under TreeBuilder) |
| domain/service/TreeBuilderTest.kt | configured folder labels override sidecar titles without changing canonical urls | deferred | asserts a folder url is unchanged by a label. `IndexHarness` is ported. This test is assigned to `tests-index-build` and has yet to be ported. Tree half: `tree_builder::tests::folder_labels_override_the_guides_sidecar_title_without_changing_its_url` |
| domain/service/TreeBuilderTest.kt | the deeply nested page sits four folders down with its full url | deferred | This test is assigned to `tests-index-build` and has yet to be ported. The folder prefix `notes/deeply/nested/folder` is asserted at the builder by the extra fixture test, the page URL by its golden row. Tree half: `tree_builder::tests::the_treasure_page_sits_four_folders_down_with_its_full_url` |
| domain/service/TreeBuilderTest.kt | folder url is percent-encoded on emit; a collision-loser folder (and its subtree) carries null | deferred | This test is assigned to `tests-index-build` and has yet to be ported. The builder half, same folders and emitted values, is the extra test `canonical_url_builder::tests::the_tree_builder_collision_tree_gives_the_winner_folder_a_url_and_the_loser_subtree_none` and the tree half is `tree_builder::tests::a_percent_encoded_folder_url_and_a_collision_loser_folder_subtree_without_urls` |
| domain/service/IndexBuilderCheckpointTest.kt | the checkpoint listener upserts on every publish, with collision losers checkpointed as null | deferred | the checkpointed `a-b` and the loser's null are this builder's url paths for `a b.md` and `a-b.md` (:165-176). Needs `RestartableHarness` and the checkpoint repository |
| nativeTest/domain/service/IndexBuilderNativeTest.kt | rebuild publishes a snapshot with canonical URLs and a rescan after a move records the alias | deferred | asserts `/docs/docs/start` and `/docs/archive/start` (:70, :77). The Rust tests are already native code. `IndexBuilder` (round 6 U8) is ported. The Kotlin test builds its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer` and the SQLDelight repositories). The Rust testkit provides the corresponding store, renderer and repositories (T1). This test is assigned to `tests-index-build` and has yet to be ported. |
| frameworks/ktor/RestRedirectTest.kt | redirect_from: a root-qualified alias URL is ONE 301 hop to the canonical URL; the rootless form is a miss | deferred | the alias path comes from `redirectUrlPath`. Needs the REST harness |
| frameworks/ktor/RestRedirectTest.kt | an alias to a collision loser 301s to its /p/{root}/{id} permalink: its one durable URL | deferred | the loser's null url decides the permalink target. Needs the REST harness |
| frameworks/ktor/RestRedirectTest.kt | /browse/{file-path} 302s the exact content-relative file path to the canonical URL | deferred | each `Location` is a page's canonical url (:201-218), including `release-notes-2026` and the percent-encoded Japanese slug. Needs the REST harness |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok.json: a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | deferred | the golden's `url` and the published `/docs/guides/golden-create` (:99-100) come from this builder. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok-unicode.json: a 201 create's url is the slugified urlPath, NOT the raw on-disk path | deferred | the url `/docs/guides/caf%C3%A9-%CF%89` (:120-121) is the slug override `Café Ω` through this builder, then percent-encoded. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteGoldenTest.kt | the 201 identity falls back to the /p/{root}/{id} permalink for a path-space loser (no fabricated /docs/<raw path>) | deferred | the loser's null url (:144) decides the permalink fallback. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteGoldenTest.kt | the 201 resolves by the WRITTEN LOCATION, so a bare id held by another root can never leak its url | deferred | the url `/docs/guides/ours` (:183) comes from this builder. Needs `WritePipeline` and the multi-root REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| acceptance/ForeverApiGoldenSuite.kt | PB-WRITE-1: the write snapshot corpus (13 tests; raw round-trip, 409/422 split, present-null commit, 201 create id+url + url-divergence, unindexed-create url:null, loser permalink fallback, P5 PUT degrade 202 DTO + C1 create degrade 202 DTO) | deferred | runs the Kotest `WriteGoldenTest` class through `SelectedSuite` and requires at least 13 tests (:230); four of them have rows above. The suite wrapper belongs to the acceptance harness |
| frameworks/ktor/RestRoutingTest.kt | by-path resolves canonical AND alias paths; the alias response carries the CURRENT canonical url | deferred | the canonical url and the alias path `old/deployment` come from this builder. Needs the REST harness |
| frameworks/ktor/RestRoutingTest.kt | a slug-collision loser keeps url=null yet stays reachable at the bare /p/{id} (serves the shell) | deferred | the loser's null url. Needs the REST harness |
| frameworks/ktor/WriteRouteCreateTest.kt | a supplied slug drives the filename and the canonical url/slug | deferred | the created page's url and slug come from this builder on the next rebuild. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteRouteCreateTest.kt | a create colliding on canonical slug is 409 slug_conflict, writes nothing, and does not displace the owner | deferred | the owner's URL `foo` comes from its frontmatter slug override; the 409 is `WritePipeline`'s decision over it. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteRouteCreateTest.kt | a new folder slug-colliding with an existing folder is 409 slug_conflict and keeps the owner's URLs | deferred | `WritePipeline.kt:303` walks `folderUrlPaths`, and the owner's by-path URL `foo/old` comes from this builder. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteRouteCreateTest.kt | a create whose URL is owned by an existing redirect_from alias is 409 slug_conflict | deferred | the alias `bar` is `redirectUrlPath("bar")`. Needs `WritePipeline` and the REST harness (row also under UrlAliasRegistry). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
| frameworks/ktor/WriteRouteCreateTest.kt | two concurrent creates in case-variant folders (same folder URL, different files) yield exactly one 201 and one conflict | deferred | `Foo` and `foo` slug to one folder segment, which `WritePipeline.kt:303` reads from `folderUrlPaths` once the first create is published; the 409 is the pipeline's decision. Needs `WritePipeline` and the REST harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the REST harness (T3). |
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
| domain/service/IndexBuilderMultiRootTest.kt | link reports are rooted: identical relative paths in two roots never merge their failures (the codex confirm-round pin) | deferred | Needs `IndexBuilder`, its multi-root world and the Markdown renderer to produce the outcomes. The checker half, over the snapshot those two `guides/g.md` pages render to, is `link_checker::tests::identical_relative_paths_in_two_roots_report_only_the_root_whose_anchor_is_broken`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE rebuild repairs an incoming broken link and fires its coordination scan | deferred | asserts one broken link before the create and none after (:159, :169). `WritePipeline` (round 6 U9), `IndexHarness` (T1) and the Markdown renderer are ported. This test is assigned to `tests-index-write-search-db` and has yet to be ported. |
| acceptance/Phase1AcceptanceTest.kt | link gate: zero broken links across the fixture tree EXCEPT the pinned manifest set | deferred | Compares (page path, text, target, wire value) of every report entry, in order, with `golden/known-broken-links.json` read through `KnownBrokenLink`. `IndexHarness` and the Markdown renderer are ported for use over the fixture tree. This test is assigned to `tests-index-build` and has yet to be ported. The Rust test should read the same golden in place. |
| nativeTest acceptance/Phase1AcceptanceNativeTest.kt | link gate inside the image - zero broken links except the pinned manifest set | deferred | The native tier is dropped; the scenario is the JVM row above |
| frameworks/ktor/ReadGoldenTest.kt | validate-links-broken.json: the PINNED 2-unresolved + 1-broken-anchor gate (master §2.6 acceptance 3) | deferred | `GuardedReadFacade::validate_links` is ported and filters the report to the page. The validate-links route (plainbase-http) and REST harness are still needed to compare the response's `broken` list with `golden/rest/validate-links-broken.json` |
| frameworks/ktor/ReadGoldenTest.kt | validate-links-clean.json: a page whose every link + anchor resolves reports `{broken:[]}` | deferred | `GuardedReadFacade::validate_links` is ported. The validate-links route and REST harness are still needed for the comparison with `golden/rest/validate-links-clean.json` |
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

## SectionSplitter and SearchIndexer

Ported in this unit: `SectionSplitter` (`section_splitter.rs`) and `SearchIndexer` (`search_indexer.rs`). Their test rows
are below. The Kotlin test files `SearchIndexerTest.kt`, `SectionSplitterPropertyTest.kt` and `SectionSplitterGoldenTest.kt`
are the subject files, so every test in them has a row. Other test files only construct these types as harness
plumbing; the consumer rows at the end are the ones whose assertions read a `sync`, `rebuild` or `syncPage` result.

Rows for `SearchIndexerTest.kt` follow its spy and hook design. `SectionSplitter` is a concrete type, so the port has no
`spyk`. Instead, `SectionSplitter::split` appends `split:<id>` to a `#[cfg(test)]` per-thread call log (`section_splitter::call_log`)
while the test has turned splits on with `call_log::spy()`. The fake engine in `search_indexer::tests` appends its own
calls to the same log, the ones the Kotlin hooks name. So one ordered sequence holds the engine calls and the splits,
and each Kotlin `verify(exactly = N) { splitter.split(...) }` becomes an exact count in that sequence. Test threads
do not share the log. Production code is unchanged. The Kotlin hook label `state` is recorded as `indexedState`. The Kotlin
failures are `IllegalStateException`, and the Rust authority closures return `StoreError`. Those rows check the failure
message, which Kotlin's `shouldBe failure` identity check cannot carry across to Rust.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| SearchIndexerTest.kt | add: a page the engine lacks is indexed; nothing is deleted | `search_indexer::tests::add_a_page_the_engine_lacks_is_indexed_nothing_is_deleted` | ported, same inputs and expected values |
| SearchIndexerTest.kt | change: a contentHash drift re-indexes exactly that page | `search_indexer::tests::change_a_content_hash_drift_re_indexes_exactly_that_page` | ported, same inputs and expected values |
| SearchIndexerTest.kt | move: a path change WITHOUT a content change still re-indexes (path rides the documents) | `search_indexer::tests::move_a_path_change_without_a_content_change_still_re_indexes_path_rides_the_documents` | ported, same inputs and expected values |
| SearchIndexerTest.kt | root-only change: same hash, same relative path, different root still re-upserts (the engine key distinguishes roots) | `search_indexer::tests::root_only_change_same_hash_same_relative_path_different_root_still_re_upserts_the_engine_key_distinguishes_roots` | ported, same inputs and expected values |
| SearchIndexerTest.kt | root rides the split documents: every PageDocuments carries its page's root | `search_indexer::tests::root_rides_the_split_documents_every_page_documents_carries_its_pages_root` | ported, same inputs and expected values |
| SearchIndexerTest.kt | delete: a RETIRED page is deleted; nothing is indexed | `search_indexer::tests::delete_a_retired_page_is_deleted_nothing_is_indexed` | ported, same inputs and expected values |
| SearchIndexerTest.kt | a page gone from the snapshot without current retirement authority is kept | `search_indexer::tests::a_page_gone_from_the_snapshot_without_current_retirement_authority_is_kept` | ported, same inputs and expected values |
| SearchIndexerTest.kt | a bound engine row hidden by policy is deleted even when the snapshot still contains it | `search_indexer::tests::a_bound_engine_row_hidden_by_policy_is_deleted_even_when_the_snapshot_still_contains_it` | ported, same inputs and expected values |
| SearchIndexerTest.kt | unchanged corpus: the no-op fast path makes ZERO engine calls beyond the state read | `search_indexer::tests::unchanged_corpus_the_no_op_fast_path_makes_zero_engine_calls_beyond_the_state_read` | ported. `confirmVerified` is checked as one `indexedState` call and an empty mutation list; the port makes no search call, and its engine double has no call the indexer could make unseen |
| SearchIndexerTest.kt | mixed delta: one add + one change + one delete + one unchanged, each routed exactly once | `search_indexer::tests::mixed_delta_one_add_one_change_one_delete_one_unchanged_each_routed_exactly_once` | ported, same inputs and expected values |
| SearchIndexerTest.kt | self-healing framing: an emptied engine state means a FULL upsert, no special path | `search_indexer::tests::self_healing_framing_an_emptied_engine_state_means_a_full_upsert_no_special_path` | ported, same inputs and expected values |
| SearchIndexerTest.kt | cold-start full upsert streams in bounded batches, not one corpus-sized index call | `search_indexer::tests::cold_start_full_upsert_streams_in_bounded_batches_not_one_corpus_sized_index_call` | ported, 600 pages, `SearchIndexer::INDEX_BATCH` 256 |
| SearchIndexerTest.kt | sync reads durable retirement once before engine state and filters unchanged, retired, and missing input | `search_indexer::tests::sync_reads_durable_retirement_once_before_engine_state_and_filters_unchanged_retired_and_missing_input` | ported; the order log is the Kotlin order (`authority`, `indexedState`, `delete`, `index`) |
| SearchIndexerTest.kt | sync excludes retired unchanged, changed/path-moved, and engine-missing inputs before splitting | `search_indexer::tests::sync_excludes_retired_unchanged_changed_path_moved_and_engine_missing_inputs_before_splitting` | ported with the spy. The call log is exactly `authority`, `indexedState`, `split:<idA>`, `index`: `verify(exactly = 1)` on `split` of idA and `verify(exactly = 0)` on every other page are both that one split entry. The Kotlin hook label `state` is `indexedState`. The exclusion half is also checked by the deleted set and the indexed page list |
| SearchIndexerTest.kt | rebuild reads authority once, forwards the full set, streams accepted pages, and returns accepted count | `search_indexer::tests::rebuild_reads_authority_once_forwards_the_full_set_streams_accepted_pages_and_returns_accepted_count` | ported with the spy. The call log is exactly `authority`, `rebuild`, `split:<idA>`, `split:<idC>`: the splitter logs each page when the stream pulls it, so a split before `rebuild` or an eager split fails it, and the retired page's absence is `verify(exactly = 0)`. Returns `usize` where Kotlin returns `Int` |
| SearchIndexerTest.kt | rebuild reads authority before splitting and propagates the original read failure without work | `search_indexer::tests::rebuild_reads_authority_before_splitting_and_propagates_the_original_read_failure_without_work` | ported with the spy. Returns `RebuildError::Store` carrying the authority's `StoreError`; the message is checked, not the exception identity. The call log is empty, which is Kotlin's `verify(exactly = 0) { splitter.split(any()) }` and the absence of `rebuild` |
| SearchIndexerTest.kt | a nonempty retirement set disjoint from engine and snapshot is a no-op | `search_indexer::tests::a_nonempty_retirement_set_disjoint_from_engine_and_snapshot_is_a_no_op` | ported, same inputs and expected values |
| SearchIndexerTest.kt | whole-set authority failure aborts before indexedState, splitting, or mutation | `search_indexer::tests::whole_set_authority_failure_aborts_before_indexed_state_splitting_or_mutation` | ported with the spy. Returns `SearchIndexError::Store`; the message is checked, not the exception identity. The call log is empty, which is Kotlin's `verify(exactly = 0) { splitter.split(any()) }` |
| SearchIndexerTest.kt | point authority is read once and refuses without whole-state, split, or index work | `search_indexer::tests::point_authority_is_read_once_and_refuses_without_whole_state_split_or_index_work` | ported. The message is compared as Kotlin compares it: `cannot sync retired/unbound page root=<root> id=<id>`, returned as `SearchIndexError::RetiredOrUnbound`. The call log is empty, which is Kotlin's `verify(exactly = 0) { splitter.split(any()) }` |
| SearchIndexerTest.kt | point authority failure propagates without a whole-state read or provider work | `search_indexer::tests::point_authority_failure_propagates_without_a_whole_state_read_or_provider_work` | ported with the spy. Returns `SearchIndexError::Store`; the message is checked, not the exception identity. The call log is empty, which is Kotlin's `verify(exactly = 0) { splitter.split(any()) }` |
| SearchIndexerTest.kt | point authority permits one split and one single-page index without a whole read | `search_indexer::tests::point_authority_permits_one_split_and_one_single_page_index_without_a_whole_read` | ported with the spy, same inputs and expected values. The call log is exactly `split:<idA>`, `index`, which is Kotlin's `verify(exactly = 1) { splitter.split(match { it.id == idA }) }` and then the index |
| SectionSplitterPropertyTest.kt | no C0 (except \\t \\n) survives into any document text field | `section_splitter::tests::no_c0_except_t_n_survives_into_any_document_text_field` | ported as proptest, 1000 cases (Kotest 6.2.5's default iteration count; the build sets no override). The three arms keep Kotest's lengths (C0-heavy 0 to 12, `a` to `z` 0 to 16, any code point 0 to 10) and its nested `merge` weights (1:1:2, a fair coin per `merge` in the jar's bytecode). The C0-heavy and `a` to `z` arms are uniform picks over the same alphabets, as Kotest's `Arb.of` and `Codepoint.az()` are. The any-code-point arm draws uniformly from U+0000 to U+10FFFF, as `Arb.codepoints()` does, through `prop_filter_map` to scalar values. Surrogates U+D800 to U+DFFF cannot be a Rust `char`, so about 0.2% of draws are dropped and not reproduced. Kotest's edge cases (2% of draws by default) are not reproduced. Kotest runs unseeded; this runs unseeded too |
| SectionSplitterPropertyTest.kt | C0 stripping pin: bans removed (\\r included), \\t and \\n kept, everything else untouched | `section_splitter::tests::c0_stripping_pin_bans_removed_r_included_t_and_n_kept_everything_else_untouched` | ported, same input and expected body |
| SectionSplitterPropertyTest.kt | heading_path is consistent with heading levels (independent oracle) and ends in the OWN text | `section_splitter::tests::heading_path_is_consistent_with_heading_levels_independent_oracle_and_ends_in_the_own_text` | ported as proptest, 1000 cases, outlines of 0 to 20 headings at levels 1 to 6 with 1 to 8 letter texts (`Codepoint.az()` is an `Arb.of` over `a` to `z` in the jar's bytecode); the oracle is the same backwards walk. Kotest's edge cases (for example `Arb.int(1..6)` at 1 and 6, `a` for the letters) are not reproduced |
| SectionSplitterPropertyTest.kt | preamble text becomes the page-level body; no preamble section means an empty one | `section_splitter::tests::preamble_text_becomes_the_page_level_body_no_preamble_section_means_an_empty_one` | ported, same inputs and expected values |
| SectionSplitterPropertyTest.kt | §C2 scalar-or-list collapse: a scalar tags/aliases value reads as a one-item list | `section_splitter::tests::c2_scalar_or_list_collapse_a_scalar_tags_aliases_value_reads_as_a_one_item_list` | ported, same inputs and expected values. The `Frontmatter.strings` half is `frontmatter::a_scalar_tags_aliases_value_reads_as_a_one_item_list` |
| SectionSplitterPropertyTest.kt | status defaults to active; an explicit scalar wins | `section_splitter::tests::status_defaults_to_active_an_explicit_scalar_wins` | ported, same inputs and expected values |
| SectionSplitterGoldenTest.kt | the golden covers both frozen pages | not applicable | asserts the key set of the golden TSV, not splitter output |
| SectionSplitterGoldenTest.kt | guides/deploy-guide.md: the exact section set matches the golden | `plainbase_markdown::renderer_tests::rendered_sections_pass_through_the_domain_splitter` (renderer/splitter projection) | Both original demo pages render through the real domain splitter and match all seven unchanged golden rows, including body and heading path. Full IndexHarness rebuild remains with the testkit. |
| SectionSplitterGoldenTest.kt | index.md: the exact section set matches the golden | `plainbase_markdown::renderer_tests::rendered_sections_pass_through_the_domain_splitter` (renderer/splitter projection) | Both original demo pages render through the real domain splitter and match all seven unchanged golden rows, including body and heading path. Full IndexHarness rebuild remains with the testkit. |
| SectionSplitterGoldenTest.kt | guides/deploy-guide.md: every document repeats the page identity and metadata | deferred | Same blockers as the row above |
| SectionSplitterGoldenTest.kt | index.md: every document repeats the page identity and metadata | deferred | Same blockers as the row above |
| SectionSplitterGoldenTest.kt | deploy-guide metadata: §C2 flow-list tags, owner, no status key -> active default | deferred | Same blockers as the row above. The splitter half is the `status` default in `section_splitter::tests::status_defaults_to_active_an_explicit_scalar_wins` |
| SectionSplitterGoldenTest.kt | index.md metadata: explicit status passes through; heading field is the OWN text only | deferred | Same blockers as the row above |
| IndexCollaboratorAuthorityTest.kt | lexical scanner characterization | not applicable | source and reflection fence (file KDoc); checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service non-class declaration inventory | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | source-index semantic characterization | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | source-index exact independent fixtures | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | source-index alias, generic, and scoped type references remain discriminating | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | callback type regions preserve consumer scope and alias resolution | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | source-index callback regions and erased constructor results stay bounded | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | reader direct surface | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | identity helper direct surface | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | snapshot assembler direct surface | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | passive schema | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | passive deferred surface | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | dependency public authority exposure | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | assembler materialized result graph | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | same-spelled member shadows imported constructor in value resolution | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | same-spelled callback and local declarations retain their legal scopes | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | same-spelled member leaves the reached public graph clean | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | indexing passive confinement | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | loadability and source ownership cross-check | not applicable | source and reflection fence; checks the Kotlin source tree, not behavior |
| IndexBuilderReindexConcurrencyTest.kt | a reindex cannot regress the engine behind a concurrent watcher rebuild's newer snapshot | deferred | Consumer. Drives `SearchIndexer.sync` under concurrency and asserts engine state. Needs `IndexBuilder` and the concurrency harness. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| IndexBuilderReindexTargetedTest.kt | reindex(target) re-renders exactly one page and shares every other page instance | deferred | Consumer. `IndexBuilder.reindex`; the search side is `SearchIndexer::sync_page`. Needs `IndexBuilder`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexBuilderReindexTargetedTest.kt | reindex's render, search, AND checkpoint work are independent of corpus size | deferred | Consumer. Counts the search work of one reindex, which is `sync_page`. Needs `IndexBuilder` and the corpus harness. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexBuilderReindexTargetedTest.kt | a full rebuild DOES write the checkpoint once: proving the reindex asymmetry | deferred | Consumer. The checkpoint is `IndexBuilder`'s. Needs `IndexBuilder`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexBuilderReindexTargetedTest.kt | reindex throws IllegalStateException on a vanished save-path page (never a silent no-op) | deferred | Consumer. `IndexBuilder.reindex` failure path. Needs `IndexBuilder`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| IndexBuilderReindexTargetedTest.kt | a page save precomputes that page with watcher events disabled | deferred | Consumer. Needs `IndexBuilder` and the write pipeline. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1), and on the discussion adapters `DiscussionDb` and `LocalDiscussionStore` (T2). |
| IndexBuilderReindexTargetedTest.kt | a failing search sync never loses the page precompute | deferred | Consumer. The failing call is `SearchIndexer::sync_page` returning `SearchIndexError::Store`; the test asserts `IndexBuilder`'s precompute survives it. Needs `IndexBuilder`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| SearchRetirementBacklogTest.kt | 4096 retired identities do not cause no-op mutations and explicit rebuild carries only live control rows | deferred | Consumer. Asserts the mutations of `SearchIndexer::sync` and the retired set of `rebuild` at 4096 identities. Needs SearchRetirementWorld; the FTS5 adapter is ported (`ledger/store/search.md`) |
| WritePipelineLockOrderingTest.kt | a watcher rebuild racing a save cannot deadlock, and the save re-syncs search | deferred | Consumer. Needs `WritePipeline` and `IndexBuilder`; the search re-sync is `SearchIndexer::sync_page`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| WritePipelineCrossRootReindexTest.kt | a second root starting to hold the id mid-save must NOT send the reindex at the other root's file | deferred | Consumer. Needs `WritePipeline`; the observable is the search reindex call. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| WritePipelineCrossRootReindexTest.kt | a second root starting to hold the id mid-save must NOT let a rename slip past the edit-classification guard | deferred | Consumer. Needs `WritePipeline`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| WritePipelineTest.kt | a create whose search sync fails is WrittenButUnindexed; the dirty row is retained and reconcile recovers it | deferred | Consumer. The failing call is `SearchIndexer::sync_page` (`SearchIndexError::Store`), which `WritePipeline` turns into `WrittenButUnindexed`. `WritePipeline` (round 6 U9) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-write-search-db` and has yet to be ported. |
| AbsenceInterleavingHarnessTest.kt | C5.1 confirmation advances freshness before stale proof apply, with a positive reap control | deferred | Driver. `AbsenceWorld` calls `SearchIndexer.sync` at AbsenceInterleavingHarnessTest.kt:130; the assertion is on absence classification. Needs the absence harness |
| AbsenceInterleavingHarnessTest.kt | EPOCH provenance - the stale-discard line names EPOCH | deferred | Driver, as the row above. Body not read in full by this unit |
| AbsenceInterleavingHarnessTest.kt | CARRY - a root skipped this pass keeps EVERY page of its last-good section, by count and by identity | deferred | Driver, as the row above |
| AbsenceInterleavingHarnessTest.kt | CONTROL ($source) - with NO event injected the pass DOES reap; without this the matrix passes vacuously | deferred | Driver, as the row above |
| AbsenceInterleavingHarnessTest.kt | $source: $event at $boundary reaps NOTHING - evidence gathered before it authorizes nothing after | deferred | Driver, as the row above |
| RootDeleteAuthorityTest.kt | a search REINDEX during an outage keeps the unscanned root's engine rows - a reindex is not a mass delete | deferred | Consumer. Wires `SearchIndexer` through the `builder` helper (RootDeleteAuthorityTest.kt:377) and asserts the engine rows after `rebuild`. Needs `IndexBuilder` and the authority harness. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| MultiRootCorpusPerfTest.kt | 1,000 pages in 1 root vs 3: rebuild / create / render (ratios recorded, the 1-root literals gated) | deferred | Performance gate over `IndexBuilder` and `SearchIndexer::rebuild`. Needs the corpus harness; not run by this unit |
| WritePathCorpusPerfTest.kt | write-path ceilings: create/solo-save/blocked-save at 1,000 pages + the 250-page slope (recorded, tripwired) | deferred | Performance gate over the write path, which reaches `SearchIndexer::sync_page`. Needs `WritePipeline` and the corpus harness. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| WritePathCorpusPerfTest.kt | serve-shape create: full passes at the scan chokepoint: binding LOCAL observation, never a CI gate | deferred | Performance gate, as the row above |
| native:frameworks/search/SearchRetirementWiringNativeTest.kt | sequential retirement exclusion refusal reclaim and targeted upsert use real callbacks in-image | deferred | Native image. Wires `SearchIndexer` with the real callbacks and exercises the targeted upsert (`sync_page`). The FTS5 adapter is ported in plainbase-store (`ledger/store/search.md`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| native:frameworks/search/SearchRetirementWiringNativeTest.kt | after-capture reclaim waits for old swap then publishes through real create in-image | deferred | Native image. Publishes through `SearchIndexer::rebuild` or `sync`. The FTS5 adapter is ported in plainbase-store (`ledger/store/search.md`). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| RootDeleteAuthorityTest.kt | a root that scans to ZERO pages with durable rows, whose corpus we never saw, is a BROKEN VIEW: nothing is deleted | deferred | Consumer. Wires `AbsenceWorld.indexer` as the publication-listener `sync` and asserts the engine still holds the unread rows (:141, :163), the delete-only-retired rule of `sync`. Needs AbsenceWorld; the FTS5 adapter is ported (`ledger/store/search.md`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| RootDeleteAuthorityTest.kt | a watched drain without an accepted proof does NOT reap - it remains in LIMBO | deferred | Consumer. As the row above; asserts the engine row survives the drain (:190, :200) |
| AbsenceAuthorityTest.kt | the handbook decoy: a 3-page scan of a DIFFERENT tree reaps NOTHING from the 497 rows it cannot see | deferred | Consumer. Wires `AbsenceWorld.indexer` as the publication-listener `sync` and asserts the engine still holds the unread corpus (:80). Needs AbsenceWorld; the FTS5 adapter is ported (`ledger/store/search.md`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| AbsenceAuthorityTest.kt | inode reuse + a ZERO-page scan reaps nothing - and 'this process saw the corpus once' is not evidence | deferred | Consumer. As the row above; asserts the engine row survives (:163) |
| ObservationEpochConvergenceTest.kt | an ONLINE DELETE inside an unbroken epoch REAPS - the binding retires, the checkpoint and the search row go with it | deferred | Consumer. Wires `AbsenceWorld.indexer` as the publication-listener `sync` and asserts the retired page's engine row is gone (:61), the delete half of `sync`. Needs AbsenceWorld; the FTS5 adapter is ported (`ledger/store/search.md`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| SearchRetirementRecoveryTest.kt | lost delivery survives close and reopen, then startup rebuild removes the stale retired row | deferred | Consumer. `SearchRetirementWorld` wires `SearchIndexer` as the publication-listener `sync` (SearchRetirementWorld.kt:390) and behind `rebuildSearchIndex` and `reindex` (:396); the test asserts engine keys and search totals after them (:36-77). Needs SearchRetirementWorld; the id map and FTS5 adapters are ported (`ledger/store/sqldelight.md`, `ledger/store/search.md`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on SearchRetirementWorld (T1). |
| SearchRetirementRecoveryTest.kt | lost search delivery is recovered by the next real rescan | deferred | Consumer, as the row above (engine assertions at :104-121) |
| SearchRetirementRecoveryTest.kt | lost delivery followed by two failed publications needs explicit-only recovery | deferred | Consumer, as the row above (engine assertions at :134-157) |
| SearchRetirementRecoveryTest.kt | retirement followed by failed render is recovered by immediate explicit rebuild | deferred | Consumer, as the row above (engine assertions at :172-173; `rebuildSearchIndex` at :190 feeds the recovery observation at :202) |
| SearchRetirementRecoveryTest.kt | a failed render without retirement carries an unavailable root and self-heals a missing engine row | deferred | Consumer, as the row above (engine assertions at :222-248) |
| SearchRetirementRecoveryTest.kt | a successful retirement removes the stale row during the same publication sync | deferred | Consumer, as the row above; asserts the retired row is gone after one publication `sync` (:260-272) |
| SearchRetirementRecoveryTest.kt | retirement failure then unavailable-root carry incrementally removes only the victim | deferred | Consumer, as the row above (recovery observation at :309) |
| SearchRetirementRecoveryTest.kt | retirement failure and carried section recover through explicit rebuild after search outage | deferred | Consumer, as the row above (engine assertions at :350-351; `rebuildSearchIndex` at :355 feeds the recovery observation at :367) |
| SearchRetirementRecoveryTest.kt | partial retired deletion commits one page, rolls back the late page, and retries durably | deferred | Consumer, as the row above; the stale rows reach the provider's `delete` through `sync` (engine assertions at :403-484) |
| SearchRetirementRecoveryTest.kt | restored old search rows survive failed delivery, then explicit search-only cleanup | deferred | Consumer, as the row above; asserts `rebuildSearchIndex() shouldBe 4`, the accepted count `rebuild` returns, and the engine keys after it (:579-582) |
| SearchRetirementRecoveryTest.kt | a detached explicit root removes its retired victim while carrying its unretired rows | deferred | Consumer, as the row above; asserts `rebuildSearchIndex() shouldBe 2` and the engine keys (:631-632), the `retired + hidden` swap set of `rebuild` with a root that has no policy |
| SearchRetirementTargetedTest.kt | a stale authorized edit remains dirty until same-path reclaim, then reconciles | deferred | Consumer. The targeted reindex reaches `SearchIndexer::sync_page` through `SearchRetirementWorld`; the test asserts the engine row and search totals before and after reclaim (:43-57). Its `WriteOutcome` half is in `model.md`. Needs `WritePipeline` and `SearchRetirementWorld`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on `SearchRetirementWorld` (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| SearchRetirementTargetedTest.kt | a live targeted write surfaces a point-authority failure and recovers without a whole read | deferred | Consumer, as the row above; the failing point read is `sync_page`'s authority check (engine assertions at :85-94) |
| SearchRetirementTargetedTest.kt | a proof from the post-CAS hook clears the dirty row and targeted refusal does not recreate it | deferred | Consumer, as the row above; asserts one point read, no whole read and no index call (:143-145), then the `reindex` refusal, which is `sync_page`'s `SearchIndexError::RetiredOrUnbound`, and the search totals after it (:149-155) |
| SearchRetirementReclaimConcurrencyTest.kt | same-path create waits behind a gated old explicit swap and then indexes successfully | deferred | Consumer. Runs `rebuildSearchIndex` (`rebuild`) against a concurrent create (`sync_page`) through `SearchRetirementWorld` and asserts the engine row and search counts (:35-106). Its `WriteOutcome` half is in `model.md`. Needs `WritePipeline`, `SearchRetirementWorld` and gated threads. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on `SearchRetirementWorld` (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| SearchRetirementReclaimConcurrencyTest.kt | a creator reclaim before whole-set capture leaves the retained old row until creator publication | deferred | Consumer, as the row above (engine assertions at :123-201) |
| SearchRetirementReclaimConcurrencyTest.kt | a post-capture creator fails both index attempts and dirty reconciliation restores the reclaimed page | deferred | Consumer, as the row above (engine assertions at :278-294) |
| frameworks/cli/ForceRetireSearchRecoveryTest.kt | force-retire absent victim survives startup recovery without a new retirement inference | deferred | Consumer. Asserts the engine keys after the startup publication `sync` through `SearchRetirementWorld` (:60-61). Needs the force-retire CLI and `SearchRetirementWorld` |
| frameworks/cli/ForceRetireSearchRecoveryTest.kt | force-retire absent victim survives offline CLI reindex with the exact four-page corpus | deferred | Consumer. Asserts the engine keys after the offline reindex, whose search half is `rebuild` (ReindexCommand.kt:184-212), at :103-104. Needs the CLI |
| frameworks/cli/ForceRetireSearchRecoveryTest.kt | force-retire present unchanged victim is reclaimed by the next startup pass at its own path | deferred | Consumer, as the first row of this file (:145) |
| frameworks/cli/ForceRetireSearchRecoveryTest.kt | force-retire present changed victim is reclaimed by offline CLI reindex | deferred | Consumer, as the second row of this file (:197) |
| frameworks/cli/LostDataDirRecoveryTest.kt | a lost DATA_DIR boots clean: fresh migrated DB, materialized id survives, fresh id minted, search answering | deferred | Consumer. Its boot fixture constructs `SearchIndexer` (:307) and wires `sync` as a publication listener (:330); the test asserts the engine keys equal the published snapshot's pages (:143). Needs the DATA_DIR boot fixtures; the FTS5 adapter is ported (`ledger/store/search.md`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`, `GitCliHistoryProvider`, `ObjectContentStore`), which the testkit provides (T1). |

Rust-only tests in this section: `section_splitter::tests::a_section_naming_a_missing_heading_is_a_split_error_not_a_panic`
checks the `SplitError` that hazard 11 describes. `search_indexer::tests::rebuild_streams_a_split_failure_to_the_provider_after_the_pages_before_it`
checks that a split failure on the second page reaches the provider as a producer error after the first page is yielded.
Its call log is `rebuild`, `split:<idA>`, `split:<idB>`, where `split:<idB>` is the failing split. A stream collected
eagerly into a `Vec` of results, whether or not it short-circuits, splits both pages before `rebuild` is entered, so
the log fails it: this is a laziness check.

Left out, not about these types: `IndexHarness`, `AbsenceWorld`, `SearchRetirementWorld` and
`ContentPolicyTestConstructors.kt` (helpers, not tests). The tests of `RootDeleteAuthorityTest.kt` and
`WritePipelineTest.kt` without a row above use no search indexer (the harness default is `null`). The other tests of
`AbsenceAuthorityTest.kt` and `ObservationEpochConvergenceTest.kt`, and those of `GitAbsenceConvergenceTest.kt`,
`EpochMintRestoreRaceTest.kt`, `UnreadPageIsNotAbsentTest.kt` and `OnlineMoveIdentityTest.kt`, use `AbsenceWorld.indexer`
at most as plumbing and assert no engine state (no `engine.indexedState` or `engine.search` in their bodies).
The rule for consumer rows: a test gets a row when it builds `SearchIndexer` itself or through a domain test world
(`AbsenceWorld`, `SearchRetirementWorld`, `IndexHarness`, the `RootDeleteAuthorityTest` builder) and asserts engine
rows, search totals or the `rebuild` count. A test that reaches `SearchIndexer` only through a REST harness, a CLI
command's own wiring, the Koin or runtime composition root, or that uses it to fill the engine for an FTS5 adapter
subject, belongs to the route, CLI, wiring or adapter unit. Of the files whose bodies call `indexedState(` or
`.search(SearchQuery` (by `rg -l`), those are: `frameworks/ktor/` (`*Harness.kt`, `SearchGoldenTest`,
`SearchRootScopeTest`, `AdminRouteTest`, `RootUrlGrammarTest`, `ManagedAdmissionTest`, `RestRedirectTest`,
`FacadeGuardTest`, `MultiRootRuntimeTest`), `frameworks/koin/SearchModuleWiringTest`,
`frameworks/runtime/IndexRuntimeFactoryTest`, `frameworks/cli/ReindexCommandTest` and `IndexDestroyRebuildDrillTest`
(through `ReindexCommand.run`), the native `frameworks/cli/ReindexCommandNativeTest` and
`SearchRetirementLifecycleNativeTest`, and `frameworks/search/*` with its native tests other than
`SearchRetirementWiringNativeTest`, which has rows above. The `search/` contract fixtures in that list do not reach
`SearchIndexer` at all.

## TreeBuilder

Rust tests are in `service/tree_builder.rs`, written below as `tree_builder::tests::<name>`. Found by `rg` over
`server/src/test/kotlin` and `server/src/nativeTest/kotlin` for `TreeBuilder`, `TreeNode`, `TreeJsonCache`,
`api/v1/tree`, `folderLabels`, `pageCount`, `tree-shape`, `tree-order` and `tree.json`, then reading each hit's assertion.
Every `TreeBuilderTest.kt` test builds its index through `IndexHarness` (`IndexBuilder`, `LocalContentStore`, the
frontmatter reader and the renderer's H1 title). `IndexBuilder` is ported; the real adapters and testkit (T1) still block these integration tests, so each is deferred. Each has a builder half
with the same expected values. The temp-tree tests hand the builder, as parsed frontmatter, the values Kotlin's
`FrontmatterReader` gives for the same file text. The demo-docs tests scan `fixtures/demo-docs` with `std::fs` (folders
with their `_folder.yaml` through `FolderMeta::parse`, `.md` files as pages, other files as assets), take slugs and URL
paths from `CanonicalUrlBuilder::build`, and read `title`, `slug`, `status` and `updated` with a line scan of the
frontmatter block plus the first `# ` line, a test stand-in for reader and renderer behavior (the real adapters now exist). On every fixture page the
stand-in gives the same values for those four keys as Kotlin's `FrontmatterReader`, the titles the golden freezes, and
the same folder sidecars and asset set (no `.mmd`). It is not the harness's input in three ways: it drops every other frontmatter key
(`tags`, `aliases`, `redirect_from`, `owner`, `review_after`), it hands pages and folders over in name order where the
harness sorts pages by path and lists folders in directory-stream order, and its sidecar source label differs (log text
only). No fixture folder holds two children with the same (order, lowercased title) key, so the order never shows; the
dropped keys weaken the shape-golden test (its row says how).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/TreeBuilderTest.kt | tree shape golden: types, membership, and field values (incl. url) match | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::the_demo_docs_tree_matches_the_tree_shape_golden`, which reads `golden/tree-shape.txt` in place with the Kotlin normalization and a port of `shapeDump` (children sorted by `kt::cmp_utf16`, Kotlin's `sorted()`). It proves less than the Kotlin test: the scan drops the frontmatter keys the builder never reads, among them the valid `review_after` dates of `guides/getting-started.md` and `guides/advanced/backup-restore.md`, so a builder that took `updated` or `status` from another key would pass here and fail the Kotlin golden. Leaks of `owner`, `tags` and `review` into `updated` are covered by the `updated` builder half |
| domain/service/TreeBuilderTest.kt | ordering: guides first (order=1), api second (order=2), the rest by lowercased title | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::the_demo_docs_root_orders_guides_then_api_then_the_rest_by_lowercased_title`, same nine names |
| domain/service/TreeBuilderTest.kt | configured folder labels override sidecar titles without changing canonical urls | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::folder_labels_override_the_guides_sidecar_title_without_changing_its_url`, same labels (`guides` to `Planning`, `missing` to `Inert`) and assertions |
| domain/service/TreeBuilderTest.kt | a folder containing only assets is omitted (infra/assets), and empty folders never appear | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::the_asset_only_infra_assets_folder_is_omitted` |
| domain/service/TreeBuilderTest.kt | the deeply nested page sits four folders down with its full url | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::the_treasure_page_sits_four_folders_down_with_its_full_url`, same folder and page urls |
| domain/service/TreeBuilderTest.kt | pageCount counts DIRECT child pages only: guides=6 excludes advanced's 3, advanced=3 | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::guides_counts_its_six_direct_pages_and_advanced_its_three` |
| domain/service/TreeBuilderTest.kt | updated: a valid frontmatter date passes verbatim; absent or malformed yields null; no other frontmatter leaks | deferred | `IndexHarness` and the frontmatter reader are ported for use over a temp tree. This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::updated_passes_a_valid_date_and_drops_absent_malformed_impossible_and_signed_values`, the same eight pages with their frontmatter given as parsed values (`tags: [a, b]` as a `StringList`) and the same eight expected values |
| domain/service/TreeBuilderTest.kt | the api/overview fixture carries its editorial updated date verbatim | deferred | This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::the_api_overview_page_carries_its_editorial_updated_date` |
| domain/service/TreeBuilderTest.kt | folder url is percent-encoded on emit; a collision-loser folder (and its subtree) carries null | deferred | `IndexHarness` is ported for use over a temp tree. This row also appears under CanonicalUrlBuilder. This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::a_percent_encoded_folder_url_and_a_collision_loser_folder_subtree_without_urls`, the same three pages and four folders |
| domain/service/TreeBuilderTest.kt | lowercase mmd files are typed leaves, retain exact source paths, and do not affect pageCount | deferred | `IndexHarness` is ported for use over a temp tree. This test is assigned to `tests-index-build` and has yet to be ported. Builder half: `tree_builder::tests::lowercase_mmd_files_are_typed_leaves_with_exact_source_paths_and_no_page_count`, the same page and assets, the same `Diagram` and `pageCount`. Not ported: the Kotlin read of the file bytes through the diagram path (`Files.readString`), which tests the content store, not this file |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/tree matches the SHAPE-scoped golden (M4: types, membership, field values incl url) | deferred | needs the REST harness and the tree DTOs (`golden/rest/tree.json`). The field values this file produces there are the ones `golden/tree-shape.txt` freezes, checked by `tree_builder::tests::the_demo_docs_tree_matches_the_tree_shape_golden`, which proves less for the reason in the shape-golden row (the scan drops the frontmatter keys the builder never reads) |
| frameworks/ktor/RestGoldenTest.kt | tree child ORDERING matches the documented (not frozen) collation: updatable with review | deferred | needs the REST harness. Builder half: `tree_builder::tests::the_demo_docs_walk_matches_the_rest_tree_order_golden`, which reads `golden/rest/tree-order.txt` in place and walks the tree the same way, with the wire's `""` for the root's null path |
| acceptance/ForeverApiGoldenSuite.kt | PB-REST-1: the REST snapshot corpus (8 frozen-shape tests) | deferred | runs the Kotest `RestGoldenTest` class through `SelectedSuite` (:220); two of its tests have rows above. The suite wrapper belongs to the acceptance harness |
| frameworks/ktor/RestRoutingTest.kt | tree JSON is memoized per snapshot and invalidated by a rescan (§C4) | deferred | besides the memo identity (`TreeJsonCache`'s), it asserts the tree built from the rescanned snapshot equals the first (`second shouldBe first`, :171), which needs this file to build equal trees from equal snapshots. Needs the REST harness and a real rescan |
| frameworks/ktor/SearchInvariantTest.kt | url and title agree with the tree endpoint (§B7: snapshot fields, never engine copies) | deferred | the tree's page `url` and `title` are the `IndexedPage` fields this file copies (`TreeBuilder.kt:130`, `TreeBuilder.kt:133`). Needs the REST harness and the search engine |
| frameworks/ktor/MultiRootRuntimeTest.kt | tree display names are optional labels and never replace root url segments | deferred | asserts the root folder url `/extra` (:118), which this file builds at `TreeBuilder.kt:91`. Needs the multi-root REST harness. Builder half: `tree_builder::tests::an_empty_index_and_an_unknown_root_give_the_bare_root_folder` |
| frameworks/ktor/MultiRootRuntimeTest.kt | the tree flips its entry to available:false with an EMPTY subtree - never the stale carried listing | deferred | `TreeJsonCache` builds an unavailable root over `PageIndex.EMPTY`, and this file gives it no children. Needs the multi-root REST harness. Builder half: `tree_builder::tests::an_empty_index_and_an_unknown_root_give_the_bare_root_folder` |
| nativeTest/frameworks/ktor/RestApiNativeTest.kt | rest surface serves page json, tree, error envelope, and permalink natively | deferred | asserts the `guides` folder url as the root's first child and the two `updated` values (valid kept, `2026-02-30` null). Needs the REST services. Builder half: `tree_builder::tests::the_native_rest_pages_put_guides_first_and_keep_only_the_real_updated_date`. The Rust tests are already native code |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` names `TreeBuilder.kt` (:4425). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` names `TreeNode`, its three subtypes, `TreeBuilder` and `TreeBuilder.Sortable` (:4623-4625). Checks the Kotlin source tree, not behavior |

Left out, because their assertion is not about this file's output: `MultiRootRuntimeTest.kt` "both roots serve: pages, tree
entries in D7 order, and cross-root search hits" and "the tree's `primary` flag is the REGISTRY's primary, never the list's
first entry" (root names, `available` and `primary` are `TreeJsonCache`'s), `RootPolicyAuthzMatrixTest.kt` :507 (`editable`,
`TreeJsonCache`'s), `AuthMatrixTest.kt` :88 and :99 (status codes), `ServerBootCliContractTest.kt` :216 and :218 (the
path and an `unauthorized` error body), `SearchGrammarTest.kt` :193 (an invalid query), `PendingLaunchLifecycleLauncher.kt`
:274 and :319 (a `server_starting` 503 before admission opens), `CompanionClientIsolationObservation.kt` :98 (a `main` that
records the management-authority response for the desktop companion checks, not a test), and `WireTypeGoldenTest.kt` :90
and :481 and `ReadDtoNativeTest.kt` :34 (hand-built `TreeNodeDto` values, the DTO unit's subject).

### Rust-only tests for TreeBuilder

Folder.page_count is i32 in both the domain and REST DTO, preserving Kotlin Int's signed range.
The protocol test `folder_page_count_keeps_the_signed_kotlin_int_range_on_the_wire` projects four
fixture counts through the domain-to-DTO mapping and pins Int.MIN_VALUE, -1, zero and Int.MAX_VALUE.
The old usize type was observed red on Int.MIN_VALUE. Existing direct-child counting tests still
exercise the builder's count operation.

Expected values from the compiled Kotlin `TreeBuilder` on JDK 25 (GraalVM CE 25.3.4.1, kotlinx-datetime 0.8.0), run over
the same inputs (the classes under the native-desktop worktree's `server/build/classes/kotlin/main`, compiled after the
last change to its `domain/` sources, which are identical to this branch's):

- `tree_builder::tests::ordering_uses_the_max_order_sentinel_then_jdk_lowercase_code_points_and_keeps_ties_stable`: orders
  `MIN`, `-1`, an explicit `MAX` tied with no order, folder-page-diagram ties on one key, a proper prefix, `Α-Σ` against
  `α-σ` (the JDK's final sigma after a hyphen), U+A7D2 against U+A7D3 (Unicode 17 only), U+E000 against U+1F600, and the
  three assets that are not browser-addressable (`X.MMD`, `a\b.mmd`, `q.png`)
- `tree_builder::tests::a_label_or_sidecar_title_counts_even_when_empty_and_ties_keep_folder_order`: an empty label and an
  empty `_folder.yaml` title are titles (Kotlin's `?:` tests null only), and a tie keeps folder input order
- `tree_builder::tests::updated_and_status_follow_the_compiled_kotlin_tree_builder`: sixteen `updated` values (year 0000
  and the leap rules, months and days 00, a trailing newline, a leading space, an eleventh digit, Arabic-Indic and
  fullwidth digits) and four `status` or list-valued cases
- `tree_builder::tests::a_wide_folder_of_tied_keys_keeps_input_order_within_each_key`: 60 siblings on three keys, past
  the small-slice cutoff under which `sort_unstable_by` happens to keep order
- `tree_builder::tests::code_points_order_a_proper_prefix_first_and_differ_from_utf_16_order`: the comparator alone

Seen red, each mutant applied to `tree_builder.rs` alone and the file restored after: `kt::cmp_utf16` for the comparator
(2 tests), comparing the `Option` order (3), `sort_unstable_by` (1), `str::to_lowercase` (1), no lowercasing (4), a
prefix shape gate (1), a Unicode-digit shape gate with `kt::to_int_or_null` fields (1), pages before folders (1), a
folder title falling back to its name (2) and labels ignored in the sort title (1).

Differential, outside the repository: 150,000 generated cases (1,920,254 tree nodes) run through this port and through
the compiled Kotlin class, comparing every node's fields and the child order: zero mismatches. The cases hold one or two
roots, builds for an unknown root, nested and orphan folders with and without `_folder.yaml` (orders `MIN`, `-1`, `0`,
`1`, `2`, `MAX - 1`, `MAX`; empty and Unicode titles), folder labels including a missing path, pages with titles built
from supplementary, U+E000 to U+FFFF, sigma, dotted I, Kelvin, sharp s and Unicode-17 letters, null url paths, `status`
absent, scalar or list, `updated` from a pool of 30 edge values and random `YYYY-MM-DD` strings, wide folders of 40 to 80
tied siblings, and `.mmd`, `.MMD`, backslash and non-diagram assets. A second run over every `updated` value of 16 years
(0000 to 9999, leap and non-leap centuries) by months 00 to 13 by days 00 to 32 (7,392 values) also matched, with 5,847
accepted. Each mutant above also mismatched on the generated cases: `kt::cmp_utf16` 9,219 cases, `Option` order 52,835,
`sort_unstable_by` 9,938, `str::to_lowercase` 237, no lowercasing 52,514, prefix shape gate 8,987, Unicode-digit shape
gate 8,988, pages before folders 3,294, folder title falling back to its name 97,014, labels ignored in the sort title
11,345.

## D3 error types

This unit adds `Action`, `DenyReason`, `AccessDenied`, `RootUnavailable`, `ServiceError` and `RootStoreError`
(`policy_service.rs`), `AbsenceUnverified` (`absence_classifier.rs`), `DiscussionRefusal` (`discussion_writer.rs`),
`RootLossCandidate` (`root_loss_classifier.rs`) and `RowReadError` (`discussion/discussion_rows.rs`). It also re-types
`DiscussionStore`, `DiscussionIndex::publish`, `DiscussionRows`, `DiscussionRowWriter`, `PageAttachment::rows` and
`AdminFacade`.

No Kotlin test has one of these types as its subject alone, so no Kotlin test is ported here. The rows below are the
tests whose assertion is on one of these types: a thrown `AccessDenied`, `AbsenceUnverified` or `RootUnavailable`, a
`DenyReason`, an audit `action` string (an `Action` name), or the `absence_unverified` wire code. Each is deferred to the
unit that owns its subject; the PolicyServiceTest, CheckApproveMatrixTest, DiscussionPolicyTest and ProposalDtoNativeTest
rows were since ported by round 6 U6. They were found by `rg` over both test trees for `shouldThrow`, `assertFailsWith`,
`shouldBeInstanceOf` and `is` on the three exception types, `DenyReason.`, and `action shouldBe`, then paired with their
test names mechanically.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/PolicyServiceTest.kt | the full role x action matrix for a Human subject | `policy_service::tests::the_full_role_x_action_matrix_for_a_human_subject`; real-SQLite twin `plainbase-store` `policy_matrix::the_full_role_x_action_matrix_for_a_human_subject` | ported in round 6 U6 (its section below) |
| domain/service/PolicyServiceTest.kt | anonymous and an unknown identity (no subject_role row) deny everything | `policy_service::tests::anonymous_and_an_unknown_identity_no_subject_role_row_deny_everything`; real-SQLite twin `plainbase-store` `policy_matrix::anonymous_and_an_unknown_identity_no_subject_role_row_deny_everything` | ported in round 6 U6 |
| domain/service/PolicyServiceTest.kt | an Agent's mode maps onto the role axis: READ_ONLY -> VIEWER, PROPOSE/COMMIT -> EDITOR | `policy_service::tests::an_agents_mode_maps_onto_the_role_axis_read_only_viewer_propose_commit_editor`; real-SQLite twin `plainbase-store` `policy_matrix::an_agents_mode_maps_onto_the_role_axis_read_only_viewer_propose_commit_editor` | ported in round 6 U6 |
| domain/service/PolicyServiceTest.kt | checkEdit returns a grant on allow and audits exactly one 'allowed' row; checkRead audits nothing | `policy_service::tests::check_edit_returns_a_grant_on_allow_and_audits_exactly_one_allowed_row_check_read_audits_nothing` | ported in round 6 U6 |
| domain/service/PolicyServiceTest.kt | a denied mutating check audits exactly one 'denied' row before throwing | `policy_service::tests::a_denied_mutating_check_audits_exactly_one_denied_row_before_throwing` | ported in round 6 U6 |
| domain/service/PolicyServiceTest.kt | non-escalation: a 'role: admin' claim has ZERO effect: privilege is only the subject_role row | `policy_service::tests::non_escalation_a_role_admin_claim_has_zero_effect_privilege_is_only_the_subject_role_row`; real-SQLite twin `plainbase-store` `policy_matrix::non_escalation_a_role_admin_claim_has_zero_effect_privilege_is_only_the_subject_role_row` | ported in round 6 U6 |
| domain/service/CheckApproveMatrixTest.kt | ADMIN gets an ApproveGrant and the audit row is action=APPROVE decision=allowed | `policy_service::tests::admin_gets_an_approve_grant_and_the_audit_row_is_action_approve_decision_allowed` | ported in round 6 U6 |
| domain/service/CheckApproveMatrixTest.kt | VIEWER, EDITOR, every agent mode, and Anonymous are DENIED: the deny row is written BEFORE the throw | `policy_service::tests::viewer_editor_every_agent_mode_and_anonymous_are_denied_the_deny_row_is_written_before_the_throw` | ported in round 6 U6 |
| domain/service/DiscussionPolicyTest.kt | viewer ownership allows only matching mutations and records one decision | `policy_service::tests::viewer_ownership_allows_only_matching_mutations_and_records_one_decision` | ported in round 6 U6 |
| domain/service/DiscussionPolicyTest.kt | human discussion matrix keeps edits author-owned and viewer status starter-owned | `policy_service::tests::human_discussion_matrix_keeps_edits_author_owned_and_viewer_status_starter_owned` | ported in round 6 U6 |
| domain/service/DiscussionPolicyTest.kt | agent mode remains live and separate from the human DISCUSS role | `policy_service::tests::agent_mode_remains_live_and_separate_from_the_human_discuss_role`; real-SQLite twin `plainbase-store` `policy_matrix::agent_mode_remains_live_and_separate_from_the_human_discuss_role` | ported in round 6 U6 |
| domain/service/DiscussionPolicyTest.kt | off-mode agents still require live tokens and discussion mode capability | `policy_service::tests::off_mode_agents_still_require_live_tokens_and_discussion_mode_capability` | ported in round 6 U6 |
| domain/service/DiscussionPolicyTest.kt | configured disable precedes mode role and ownership for every known-root write | `policy_service::tests::configured_disable_precedes_mode_role_and_ownership_for_every_known_root_write` | ported in round 6 U6 |
| domain/service/DiscussionPolicyTest.kt | null-root missing facts preserve caller permissions without consulting topology | `policy_service::tests::null_root_missing_facts_preserve_caller_permissions_without_consulting_topology` | ported in round 6 U6 |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | checkApprove enforced deny+allow holds natively | `policy_service::tests::check_approve_enforced_deny_allow_holds_natively` | ported in round 6 U6 |
| frameworks/koin/DiscussionConfigWiringTest.kt | production policy and facade honor disabled detail and PURGE with an enabled sibling | deferred | asserts `AccessDenied.reason` `DISCUSSIONS_DISABLED`. Needs the Koin module and `ConfigLoader` |
| frameworks/ktor/FacadeGuardTest.kt | save(editor) mints the grant and writes; save(viewer) throws and never reaches the mutator | deferred | asserts `AccessDenied` from the mutating facade. The save path is ported. Needs the guarded route-context harness in `guard-smoke` |
| frameworks/ktor/FacadeGuardTest.kt | a denied save audits exactly one denied-EDIT row (the audited edit-check precedes any read) | deferred | asserts `AccessDenied` and the audit `action` `EDIT`. The save path is ported. Needs the guarded route-context harness in `guard-smoke` |
| frameworks/ktor/FacadeGuardTest.kt | rescan is manage-gated: viewer denied, admin reaches the rebuild | deferred | asserts `AccessDenied` from `rescan`. Needs `GuardedMutatingFacade` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | preview checks read-only topology before page or discussion I O without an audit | deferred | asserts `AccessDenied.reason` `ROOT_NOT_EDITABLE`. Needs `GuardedDiscussionFacade` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | enforced anonymous receives one denied audit before a target refusal | deferred | asserts `AccessDenied.reason` `POLICY`. Needs `GuardedDiscussionFacade` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | availability is checked after the bare decision on uncertain claimants | deferred | asserts `RootUnavailable.root`. Needs `GuardedDiscussionFacade` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | a pinned failed row retains its root and a purge may use the raw writer | deferred | asserts the audit `action` `PURGE`. Needs `GuardedDiscussionFacade` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | read-only and object topology deny before an unavailable root or store lookup | deferred | asserts `AccessDenied.reason` `ROOT_NOT_EDITABLE` and `DISCUSSIONS_UNSUPPORTED`. Needs `GuardedDiscussionFacade` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | disabled pins deny every write and preview before claims author or bytes | deferred | asserts `AccessDenied.reason` `DISCUSSIONS_DISABLED`. Needs `GuardedDiscussionFacade` |
| frameworks/ktor/ProposalAuthzRouteTest.kt | enforced: a DENIED propose does NO author resolution before the deny is audited+thrown (check-first) | deferred | Asserts `AccessDenied`. The propose path this test builds is ported in `guarded_proposal_facade.rs`, and `IndexHarness` and `LocalContentStore` are ported. The census assigns `ProposalAuthzRouteTest.kt:86` to later-ProposalRoutes. Meanwhile, the Rust-only `guarded_proposal_facade::tests::authorization_precedes_author_lookup_and_proposal_disclosure` pins denial before author lookup with different inputs (an unprivileged builtin human and a failing user repository in Rust, a READ_ONLY agent and a counting token repository in Kotlin). |
| frameworks/ktor/DiscussionRoutesTest.kt | comment $action uses the path comment id despite a valid query id | deferred | asserts the audit `action` `PURGE` or `DISCUSS`. Needs the discussion routes and the REST harness |
| frameworks/ktor/DiscussionRoutesTest.kt | enforced role and agent decisions use one rooted audit row and preserve denied files | deferred | asserts the audit `action` `PURGE` or `DISCUSS`. Needs the discussion routes and the REST harness |
| frameworks/ktor/DiscussionRoutesTest.kt | off mode permits anonymous purge but still restricts agents | deferred | asserts the audit `action` `PURGE`. Needs the discussion routes and the REST harness |
| frameworks/ktor/WriteAuthzOrderAndAuditOnceTest.kt | audits-exactly-once: a degrading agent PUT records ONE allowed EDIT row (the inner propose's), never a second EDIT@page row | deferred | asserts the audit `action` `EDIT`. The guarded save path is ported in `guarded_mutating_facade.rs`. Needs the REST harness (T3) |
| domain/service/AbsenceClassifierTest.kt | adopt ABORTS on an unverified absence - it writes ids into the operator's own files, and it will not guess | deferred | `ClassifierWorld` uses a temp tree with the ported `LocalContentStore` and `IndexHarness` SQLDelight id map (T1). The Kotlin `livePathOf` lookup has a single-claimant equivalent in the Rust id-map tests. This test is assigned to `tests-absence-adoption` and has yet to be ported. Pinned over fakes by the Rust-only `adoption_pass::tests::adopt_aborts_on_an_unverified_absence_it_writes_ids_into_the_operators_own_files_and_it_will_not_guess`, which asserts `AbsenceUnverified` from `AdoptionPass` and the binding unchanged. See `## Round 7 AdoptionPass` |
| domain/service/GitAbsenceConvergenceTest.kt | a deletion without an ancestral checkpoint or epoch remains limbo after re-inclusion | deferred | asserts `AbsenceUnverified` from `AbsenceClassifier.requireVerifiedAbsence` after a rebuild. Needs `IndexBuilder` (U8) and `AbsenceWorld` (T1); `AbsenceClassifier` is ported (round 6 U1a). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| domain/service/ProposalServiceTest.kt | rebase against an UNVERIFIED absence throws 503 - it does NOT stamp the row terminally rebase_target_gone | service/proposal_service::rebase_against_an_unverified_absence_throws_503_it_does_not_stamp_the_row_terminally_rebase_target_gone | ported in round 6 U5; asserts `AbsenceUnverified` from `rebase` |
| domain/service/ProposalServiceTest.kt | proposeEdit against an UNVERIFIED absence throws 503 - never StaleBase ('your base moved' is a lie here) | service/proposal_service::propose_edit_against_an_unverified_absence_throws_503_never_stale_base_your_base_moved_is_a_lie_here | ported in round 6 U5; asserts `AbsenceUnverified` from `proposeEdit` |
| frameworks/ktor/AbsenceUnverifiedWireTest.kt | a read for an indexed page whose bytes are unavailable is 503 absence_unverified, NEVER 404 | deferred | asserts the `absence_unverified` code and `Retry-After: 30`. Needs the REST funnel and harness |
| frameworks/ktor/AbsenceUnverifiedWireTest.kt | absence_unverified is NOT root_unavailable - two 503s, two facts, two remedies | deferred | asserts the `absence_unverified` code beside `root_unavailable` and `Retry-After: 300`. Needs the REST funnel and harness |
| frameworks/ktor/AbsenceUnverifiedWireTest.kt | the permalink of a limbo page is 503, not the 404 that tells an agent its citation was never real | deferred | asserts the `absence_unverified` code on the permalink. Needs the permalink route |
| frameworks/filesystem/LocalDiscussionStoreTest.kt | a vanished root throws root unavailable | plainbase-fs `local_discussion_store::tests::a_vanished_root_throws_root_unavailable` | Asserts typed root unavailability and callback publication from the real visit. |
| frameworks/filesystem/LocalDiscussionStoreTest.kt | a root lost mid read throws root unavailable | plainbase-fs `local_discussion_store::tests::a_root_lost_mid_read_throws_root_unavailable` | Asserts typed root unavailability after deletion during the real read. |
| frameworks/filesystem/LocalDiscussionStoreTest.kt | a root lost mid replace throws root unavailable | plainbase-fs `local_discussion_store::tests::a_root_lost_mid_replace_throws_root_unavailable` | Asserts typed root unavailability after deletion during the real replace. |
| frameworks/discussion/DiscussionBootTest.kt | an unavailable root at boot is unsynced and never an empty listing | deferred | asserts `RootUnavailable` from `DiscussionReads`, which is ported. Needs `DiscussionBoot` (`plainbase-store`) and `BootWorld` (T2) |
| frameworks/discussion/DiscussionBootTest.kt | a root found corpus missing after boot never serves an empty listing | deferred | asserts `RootUnavailable` from `DiscussionReads`, which is ported. Needs `DiscussionBoot` (`plainbase-store`) and `BootWorld` (T2) |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a tree replaced by a blank directory at runtime is root unavailable | deferred | asserts `RootUnavailable` from `visit`. Needs `LocalDiscussionStore` and the discussion world |
| frameworks/ktor/GuardedApplicationFactoryTest.kt | a known page refuses after the supplied root becomes unavailable | deferred | asserts `RootUnavailable` from a guarded read. Needs the guarded application factory |
| domain/service/AdoptionPassTest.kt | a root that vanishes BETWEEN the plan and the write aborts the run: no file mutated, no partial binding | deferred | asserts `RootUnavailable` from `apply`. `AdoptionPass` (round 7) and `LocalContentStore` are ported. The Kotlin `withTwoRoots` fixture extends `withHarness` with a second temp tree, deleted between the phases. This test is assigned to `tests-absence-adoption` and has yet to be ported. The `apply` half is pinned by `adoption_pass::tests::a_root_gone_or_unprobeable_at_apply_aborts_before_the_first_bind` |
| domain/service/AdoptionPassTest.kt | a root that vanishes DURING the write loop aborts - it is never RESURRECTED as a partial skeleton tree | deferred | asserts `RootUnavailable` from `run`. `AdoptionPass` (round 7) and `LocalContentStore` are ported. The Kotlin `withTwoRoots` fixture decorates the store to delete the real tree at the first write and checks that the store's CAS does not recreate it. This test is assigned to `tests-absence-adoption` and has yet to be ported. |
| domain/service/DiscussionUnsyncedTest.kt | a root lost mid read propagates | deferred | asserts `RootUnavailable` from `detail`. `DiscussionReads` is ported; needs `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::a_lost_root_in_detail_propagates_and_a_store_error_is_a_read_failure_with_its_text` |
| domain/service/DiscussionUnsyncedTest.kt | an unavailable root returns unknown facts and refuses lists | deferred | asserts `RootUnavailable` from `rootDiscussions` and `detail`. `DiscussionReads` is ported; needs `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::an_unavailable_root_answers_unknown_facts_and_refuses_lists_and_detail` |
| domain/service/DiscussionWriterTest.kt | page absence is classified | `discussion_writer::tests::page_absence_is_classified` | ported in round 6 U7: asserts `ServiceError::RootUnavailable` from `write` |
| domain/service/DiscussionWriterTest.kt | a root lost during a committed purge discard publishes failure and propagates | deferred | asserts `RootUnavailable`. `DiscussionWriter` is ported; needs `LocalDiscussionStore` (T2). Fake half under "Round 6 U7" |
| domain/service/DiscussionWriterTest.kt | a root lost during undo publishes failure and propagates | deferred | asserts `RootUnavailable`. `DiscussionWriter` is ported; needs `LocalDiscussionStore` (T2). Fake half under "Round 6 U7" |
| domain/service/DiscussionWriterTest.kt | a root lost during the publish reread publishes failure and propagates | deferred | asserts `RootUnavailable`. `DiscussionWriter` is ported; needs `LocalDiscussionStore` (T2). Fake half under "Round 6 U7" |
| domain/service/DiscussionWriterTest.kt | the writer maps every store and page arm | deferred | asserts `RootUnavailable` among other arms. `DiscussionWriter` is ported; needs `LocalDiscussionStore` (T2). Fake halves under "Round 6 U7" |
| nativeTest/frameworks/filesystem/LocalContentStoreRootLossNativeTest.kt | CAS Deleted on a gone root is RootUnavailable - NEVER 409 page_deleted | plainbase-fs `local_content_store::write::tests::cas_deleted_on_a_gone_root_is_root_unavailable_never_409_page_deleted` | ported in plainbase-fs: asserts `RootStoreError::Unavailable` (root `extra`, `Vanished`) from `compare_and_swap_write` and the mark; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalContentStoreRootLossNativeTest.kt | CAS Unreadable on a gone root is RootUnavailable - NEVER 503 content_unreadable | plainbase-fs `local_content_store::write::tests::cas_unreadable_on_a_gone_root_is_root_unavailable_never_503_content_unreadable` | ported in plainbase-fs: asserts `RootStoreError::Unavailable` from `compare_and_swap_write` and the mark; skips as uid 0; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalContentStoreRootLossNativeTest.kt | a CLEANUP throw on a GONE root is classified - the classifier sits at the frame's EXIT, not at its outcomes | plainbase-fs `local_content_store::write::tests::a_cleanup_throw_on_a_gone_root_is_classified_the_classifier_sits_at_the_frames_exit_not_at_its_outcomes` | ported in plainbase-fs: asserts `RootStoreError::Unavailable` from `compare_and_swap_write` and the mark; skips as uid 0; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalContentStoreRootLossNativeTest.kt | createExclusive into a gone root is RootUnavailable, and the root is NOT recreated | plainbase-fs `local_content_store::write::tests::create_exclusive_into_a_gone_root_is_root_unavailable_and_the_root_is_not_recreated` | ported in plainbase-fs: asserts `RootStoreError::Unavailable` from `create_exclusive`, the mark and no recreated root; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalContentStoreRootLossNativeTest.kt | writeAssetExclusive into a gone root is RootUnavailable - NEVER 404 PageMissing | plainbase-fs `local_content_store::write::tests::write_asset_exclusive_into_a_gone_root_is_root_unavailable_never_404_page_missing` | ported in plainbase-fs: asserts `RootStoreError::Unavailable` from `write_asset_exclusive` and the mark; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalContentStoreRootLossNativeTest.kt | a write into an UNMOUNTED root is refused - the page is never written to the mount point underneath | plainbase-fs `local_content_store::write::tests::a_write_into_an_unmounted_root_is_refused_the_page_is_never_written_to_the_mount_point_underneath` | ported in plainbase-fs: asserts `RootStoreError::Unavailable` from `create_exclusive`, the mark and no stranded page; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalDiscussionStoreNativeTest.kt | vanishedRootThrowsRootUnavailable | plainbase-fs `local_discussion_store::tests::vanished_root_throws_root_unavailable` | Asserts typed root unavailability from the real read after deleting the root. |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `AbsenceUnverified`, `DiscussionRefusal`, `Action`, `AccessDenied`, `DenyReason` and `RootUnavailable` (:4492, :4543, :4585, :4588, :4589). Checks the Kotlin source tree, not behavior |

Left out, read and judged to need no row:

- Fakes that throw `RootUnavailable` to drive another subject: `DiscussionWriterTest.kt` (`throwOn`), `AnchorPrecomputeTest.kt:287`,
  `DiscussionUnsyncedTest.kt:360`, `DiscussionReparseInterleavingTest.kt:410` and `MarkdownRouteTest.kt:200`.
- `DiscussionWriteOutcome.Refused` assertions in `DiscussionWriterTest.kt`: their subject is `DiscussionWriter`, and
  `DiscussionRefusal` only carries its status and code.
- Tests that assert the wire codes `root_unavailable`, `absence_unverified`, `root_not_editable`, `discussions_disabled`
  or `discussions_unsupported`: their subject is the edge funnel's mapping, or `DiscussionWriter`'s refusal codes. Found
  by `rg -c` over both test trees: `frameworks/ktor/RootPolicyAuthzMatrixTest.kt`, `MultiRootRuntimeTest.kt`,
  `AssetUploadRouteTest.kt`, `DiscussionRoutesTest.kt`, `RootedPermalinkMatrixTest.kt`, `WriteRouteTest.kt`,
  `ObjectHybridRouteParityTest.kt`, `RootPinRestTest.kt`, `ProposalRouteTest.kt`, `WriteGoldenTest.kt`,
  `routes/ProposeCommandParserTest.kt`, `frameworks/mcp/McpAvailabilityResultTest.kt`, `McpDiscussionTest.kt`,
  `McpServerEnforcedTest.kt`, `McpRootPinTest.kt`, the harness `McpHarness.kt`, `ServerRunTest.kt`,
  `acceptance/ForeverApiGoldenSuite.kt`, `domain/service/DiscussionWriterTest.kt` (the `absence_unverified` refusal
  code), `nativeTest/PendingLaunchLifecycleLauncher.kt`, and the name of a `LocalContentStoreRootLossNativeTest.kt` test
  already in a row above. `AbsenceUnverifiedWireTest.kt`'s other four tests (an honest 404, a retired 410, the
  self-heal, which asserts only the 503 status, and `/healthz`) are left out for the same reason. The 401 `unauthorized`
  and 403 `forbidden` assertions across the route and MCP suites follow the same rule; they are too many to list and
  were not enumerated.
- `frameworks/sqldelight/SqlDelightAuditRepositoryTest.kt:43` round-trips the string `EDIT` through the audit table; no
  `Action` is involved.
- `RootDeleteAuthorityTest.kt`, `DiscussionWatcherTest.kt`, `ObjectContentStoreQ8Test.kt`, `EnrolledRootNativeTest.kt`,
  `LocalContentStoreRootLossNativeTest.kt:110` and `:216`, and `S3ObjectClientTest.kt` name the JDK's
  `AccessDeniedException` or S3's `AccessDenied` code, not this type.

Rust-only tests in this unit (no Kotlin counterpart). The expected messages come from the Kotlin templates named in each
test's comment. Validation checked them on the JVM (GraalVM 25.3.4.1, kotlin-stdlib 2.4.20) against compiled classes
whose `domain/` and `DiscussionReadRefused.kt` sources are identical to this tree's. It compared the `message` of
`AccessDenied` (Human, Agent and Anonymous principals, and the defaulted `reason`), `RootUnavailable` (all five
`UnavailableCause` names), `AbsenceUnverified` (both constructors) and `DiscussionReadRefused`, and the `Action` and
`DenyReason` names, byte for byte with each test literal and each Rust `Display` template: 0 mismatches. Each test was
seen to fail under a mutation of the line it guards:

- `policy_service::tests::action_and_deny_reason_names_are_the_kotlin_enum_names`
- `policy_service::tests::the_access_denied_message_names_the_principal_kind_and_the_reason`
- `policy_service::tests::the_root_unavailable_message_names_the_root_and_the_cause`
- `policy_service::tests::access_denied_lifts_to_denied`
- `policy_service::tests::root_unavailable_lifts_to_root_unavailable`
- `policy_service::tests::absence_unverified_lifts_to_absence_unverified`
- `policy_service::tests::ambiguous_page_id_lifts_to_ambiguous_page_id`
- `policy_service::tests::discussion_read_failed_lifts_to_discussion_read_failed`
- `policy_service::tests::a_refused_discussion_displays_its_code`
- `policy_service::tests::a_store_unavailable_lifts_through_question_mark_to_root_unavailable`: covers both
  `From<RootUnavailable> for RootStoreError` and the `Unavailable` arm of `From<RootStoreError> for ServiceError`
- `policy_service::tests::an_internal_history_failure_keeps_the_adapter_error_on_the_source_chain`: the git adapter's
  error, kept as a `HistoryCommandException` source, is still found by walking `source()` from the `ServiceError`
- `policy_service::tests::every_other_port_failure_is_internal_with_its_text_kept`: `RootStoreError::Io` and `Other`,
  `StoreError`, `HistoryError`, `DiscussionPersistenceFailure` and `RowReadError` all become `Internal`
- `absence_classifier::tests::the_message_names_the_subject_and_the_root`
- `absence_classifier::tests::a_rooted_path_gives_its_root_and_its_tree_path`
- `root_loss_classifier::tests::a_root_store_failure_is_a_candidate_only_when_it_is_io`
- `root_loss_classifier::tests::a_history_failure_is_a_candidate_when_it_is_a_command_failure_or_io`
- `discussion_rows::tests::a_persistence_failure_converts_to_the_persistence_variant_and_keeps_its_cause`

Re-typed tests, same names and assertions: `discussion_rows::tests::writing_returns_the_body_result_and_try_writing_skips_a_busy_lock`
now uses `RowReadError` as the caller error (its `Decode` variant displays `body failure`) and `DiscussionPersistenceFailure`
for the skipped write. `page_attachment::tests::a_store_failure_reaches_the_caller_as_err`'s fake returns
`RowReadError::Decode("EIO")`, the variant whose text is its cause, so the `EIO` assertion stands.

## Round 6 U1b

Files: `service/index_inputs.rs` (types only, no test), `service/citation_factory.rs`, `service/apply_disposition.rs`, and
`service/proposal_service.rs` (only `synthetic_email`; the rest of ProposalService is U5). Row rule: a test has a row when one
of its assertions compares against a value these files produce (`CitationFactory.contentHash`, `pageLevel`, `dispositionOf`,
the `agent.plainbase.local` or `admin@builtin.plainbase.local` form of `syntheticEmail`), however the test builds its expected
side: through `CitationFactory`, or through an independent SHA-256 such as `RestGolden.contentHashOf`. A served `content_hash`
is the index's `CitationFactory.contentHash` of the file bytes. A proposal apply's outcome and `status_reason` are the
`dispositionOf` result, mapped one to one by `ProposalService.apply`. A test that passes such a value in as an input (a base
hash, an anchor, a DTO field) and asserts something else is left out, as listed below.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/ApplyDispositionTest.kt | Written -> Applied(reindexDeferred=false), carrying the commit | service/apply_disposition::written_applied_reindex_deferred_false_carrying_the_commit | ported, same inputs and expected values |
| domain/service/ApplyDispositionTest.kt | WrittenButUnindexed -> Applied(reindexDeferred=true, commit=null) | service/apply_disposition::written_but_unindexed_applied_reindex_deferred_true_commit_null | ported, same inputs and expected values |
| domain/service/ApplyDispositionTest.kt | Conflict with currentHash != proposedHash -> Conflicted (real drift) | service/apply_disposition::conflict_with_current_hash_proposed_hash_conflicted_real_drift | ported, same inputs and expected values |
| domain/service/ApplyDispositionTest.kt | Conflict with currentHash == proposedHash -> Applied (idempotent-replay; keys on EXACT bytes) | service/apply_disposition::conflict_with_current_hash_proposed_hash_applied_idempotent_replay_keys_on_exact_bytes | ported, both assertions (equal hash, then one byte different) |
| domain/service/ApplyDispositionTest.kt | Conflict with currentHash == null (page_deleted) -> Conflicted | service/apply_disposition::conflict_with_current_hash_null_page_deleted_conflicted | ported, same inputs and expected values |
| domain/service/ApplyDispositionTest.kt | Unreadable -> Failed('unreadable'): the EXACT stable string, a varying cause does NOT change the reason (no leak) | service/apply_disposition::unreadable_failed_unreadable_the_exact_stable_string_a_varying_cause_does_not_change_the_reason_no_leak | ported, both causes |
| domain/service/ApplyDispositionTest.kt | UnsupportedEdit -> Failed('unsupported_edit: <field>') | service/apply_disposition::unsupported_edit_failed_unsupported_edit_field | ported, same input |
| domain/service/ApplyDispositionTest.kt | the three create-only variants map to a STABLE, no-interpolation create_* Failed reason (C1, REACHABLE) | service/apply_disposition::the_three_create_only_variants_map_to_a_stable_no_interpolation_create_failed_reason_c1_reachable | ported, all four create-only inputs (the Kotlin test has four assertions over three variants) |
| frameworks/filesystem/LocalContentStoreCasTest.kt | a matching base_hash with no concurrent write completes the rename | plainbase-fs `local_content_store::write::tests::a_matching_base_hash_with_no_concurrent_write_completes_the_rename` | ported in plainbase-fs with the real `CitationFactory`: asserts `CasResult::Written.new_hash` against `content_hash`; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreCasTest.kt | a stale base_hash is rejected as a Mismatch with the on-disk state | plainbase-fs `local_content_store::write::tests::a_stale_base_hash_is_rejected_as_a_mismatch_with_the_on_disk_state` | ported in plainbase-fs with the real `CitationFactory`: asserts `current_hash` against `content_hash`; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalDiscussionStoreTest.kt | versions derive from the bytes read without a second file read | plainbase-fs `local_discussion_store::tests::versions_derive_from_the_bytes_read_without_a_second_file_read` | Checks the bounded version and suffix, the small version against `CitationFactory` and the byte-reader call counts. The injected hasher fails the test if the read hashes the file again. |
| frameworks/cli/ForceRetireSearchRecoveryTest.kt | force-retire present changed victim is reclaimed by offline CLI reindex | deferred | Needs `SearchRetirementWorld` (T1): its scenario fixture is not ported; Fts5SearchProvider, SearchDb and the SQL repositories are available in plainbase-store. Asserts the victim's `contentHash` against the world's `CitationFactory` |
| frameworks/discussion/DiscussionPageSupplierCacheTest.kt | should reload an evicted page and cache a match under its fresh byte hash | deferred | `LocalContentStore` is ported; its reads and writes are covered in `ledger/fs/filesystem.md`. `DiscussionReadProjection` is ported in `plainbase-guard`. The blocker is the `DiscussionWorld` harness (T2). Asserts the cached `pageHash` against `CitationFactory.contentHash` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | git-attribution: an in-glob COMMIT agent's direct commit is git-attributed to the AGENT (author == committer), not 'Plainbase' | deferred | The HTTP harness and page-write routes (T3) and `GitCliHistoryProvider` are still needed. `IndexHarness` (T1) and `GitExecutor` (`plainbase-git`) are ported. Asserts the author and committer emails equal the `agent.plainbase.local` form `synthetic_email` returns |
| frameworks/ktor/AssetUploadRouteTest.kt | an asset upload round-trips and is reachable via /assets after the post-write rebuild | deferred | Needs the unported HTTP harness and route composition. `LocalContentStore` reads, guarded writes and watches are ported; see `ledger/fs/filesystem.md` and `local_content_store::watch_tests::the_content_store_trait_delegates_reads_and_guarded_mutations`. Asserts the response `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | edit Written: 200, content_hash, on-disk identical - byte-identical to the local suite | deferred | Needs the unported `ObjectContentStore` write paths and the HTTP harness (T3). Asserts `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | edit Conflict: a stale If-Match is 409 content_changed with current_* - byte-identical to the local suite | deferred | Same blockers. Asserts `current_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | create Created: 201, content_hash + ETag, composed frontmatter on disk - byte-identical to the local suite | deferred | Same blockers. Asserts the hash of the on-disk bytes against the response hash |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | WrittenButUnindexed: a post-write hook failure is 200 with warning reindex_deferred, bytes on disk | deferred | Same blockers. Asserts `expectedHash` against `CitationFactory.contentHash` |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | byte-exact wire golden: write-put-ok shape holds identically over the hybrid | deferred | Same blockers. Asserts `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/OkfDocumentInteropTest.kt | $name preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Needs the unported HTTP harness; the Markdown adapter is available in plainbase-markdown. Asserts the ETag header against `CitationFactory.contentHash` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | in-glob COMMIT agent create is git-attributed to the agent (author == committer == the agent identity) | deferred | Needs `GitCliHistoryProvider` (behind the test's `providerOver`) for real git attribution; the test builds the facades directly, with no HTTP harness. `IndexHarness` (T1), `GitExecutor` and `ProposalService` (U5) are ported. Asserts the emails against the `synthetic_email` form |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-apply git attribution: the commit author == the snapshotted proposer, committer == the approving ADMIN | deferred | Same blockers. Asserts the emails against the `synthetic_email` form, including `admin@builtin.plainbase.local` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | git-attribution: the apply commit author == the snapshotted proposer, committer == the approving ADMIN | deferred | Same blockers. Same assertions, second apply test |
| frameworks/ktor/TypedPageCreateTest.kt | omitted and explicit null type retain exact legacy bytes including reserved filenames | deferred | The HTTP harness and page-create routes (T3) are still needed. `IndexHarness` (T1) is ported. Asserts the response `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/TypedPageCreateTest.kt | omitted and null type preserve legacy noncharacters and separators through real HTTP creation | deferred | Same blockers. Asserts `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/TypedPageCreateTest.kt | typed punctuation Unicode and numeric-looking values are string scalars with verbatim bodies | deferred | Same blockers. Asserts `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/WriteGoldenTest.kt | write-put-ok.json: a 200 Written is exactly {content_hash, commit:null}; warning ABSENT | deferred | Needs the HTTP harness (T3) and `Fixtures` (`frameworks/filesystem`), not ported. Compares a golden whose `content_hash` is `CitationFactory.contentHash` |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok.json: a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | deferred | Same blockers. Same golden construction |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok-unicode.json: a 201 create's url is the slugified urlPath, NOT the raw on-disk path | deferred | Same blockers. Same golden construction |
| frameworks/ktor/WriteGoldenTest.kt | adversarial RAW fidelity: a BOM file and an invalid-UTF-8 file round-trip GET→PUT byte-identically | deferred | Same blockers. Asserts `content_hash` and the ETag against `CitationFactory.contentHash` |
| frameworks/ktor/WriteRouteCreateTest.kt | a POST creates a page at the §A4 path with composed frontmatter + body; 201 + content_hash + ETag | deferred | Needs the unported HTTP harness and route composition. `LocalContentStore` reads, guarded writes and watches are ported; see `ledger/fs/filesystem.md` and `local_content_store::watch_tests::the_content_store_trait_delegates_reads_and_guarded_mutations`. Asserts the hash of the on-disk bytes against the response hash |
| frameworks/ktor/WriteRouteCreateTest.kt | a successful create writes the full document atomically (the target is never an empty file) | deferred | Same blockers. Asserts `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/WriteRouteTest.kt | a GET ETag round-trips byte-for-byte through PUT (200, on-disk identical, hash == ETag) | deferred | Needs the unported HTTP harness and route composition. `LocalContentStore` reads, guarded writes and watches are ported; see `ledger/fs/filesystem.md` and `local_content_store::watch_tests::the_content_store_trait_delegates_reads_and_guarded_mutations`. Asserts the ETag and `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/WriteRouteTest.kt | a BOM file and an invalid-UTF-8 file each round-trip byte-identically (RAW proves fidelity) | deferred | Same blockers. Asserts the ETag and `content_hash` against `CitationFactory.contentHash` |
| frameworks/ktor/WriteRouteTest.kt | a post-write hook failure is 200 with warning reindex_deferred; the bytes are on disk | deferred | Same blockers. Asserts `content_hash` against `CitationFactory.contentHash` |
| domain/service/AnchorPrecomputeTest.kt | a superseded snapshot is pre-computed on the next signal | deferred | `AnchorPrecompute` (U4), `IndexHarness` (T1), `DiscussionDb`, `JdbcDiscussionRows` and `LocalDiscussionStore` are ported, along with `IndexBuilder` (Round 6 U8) and `DiscussionPublicationSignal` (Round 7 discussion internals). Kotlin wires the index harness and real discussion adapters together in `PrecomputeWorld`. The port assigned to `tests-index-build` still needs that T2 discussion fixture wiring and the gated content read and controlled alarm used to supersede the snapshot. Asserts the cached `pageHash` against `CitationFactory.contentHash`. |
| domain/service/IndexBuilderReindexTargetedTest.kt | a page save precomputes that page with watcher events disabled | deferred | `IndexBuilder` (Round 6 U8), `DiscussionDb`, `JdbcDiscussionRows`, `LocalDiscussionStore`, `LocalContentStore` and the SQLDelight repositories are ported. Kotlin uses its own `ReindexHarness` over real adapters, including a counting wrapper around `FlexmarkRenderer`, and wires real discussion storage to `DiscussionPublicationSignal` and `AnchorPrecompute` with a controlled alarm. The Rust index testkit already wires real content storage, rendering and SQLDelight repositories (T1). The port assigned to `tests-index-build` still needs equivalent targeted reindex and T2 discussion fixture wiring. Asserts the cached `pageHash` against `CitationFactory.contentHash`. |
| domain/service/IndexPublicationStateTest.kt | should publish updated content without an obsolete plural observation read | deferred | Asserts `contentHash` against `CitationFactory.contentHash`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexSnapshotAssemblerTest.kt | should preserve an unread incumbent and publish a fresh peer on a complete walk | deferred | `IndexBuilder` (U8), `IndexSnapshotAssembler` (U3) and the Rust `IndexHarness` (T1) are ported. The two-rebuild test remains unported and is assigned to `tests-index-build`. Kotlin uses `IndexHarness` with a decorated `LocalContentStore` and its default `FlexmarkRenderer`, and asserts `peer.contentHash` against `CitationFactory.contentHash` of the new peer bytes. |
| domain/service/IndexSnapshotAssemblerTest.kt | should publish fresh peer content while omitting an incumbent from an incomplete walk | deferred | `IndexBuilder` (U8) and the Rust `IndexHarness` (T1) are ported. The test is assigned to `tests-index-build`. Asserts `peer.contentHash` against `CitationFactory.contentHash` of the new peer bytes. |
| domain/service/IndexSnapshotAssemblerTest.kt | should carry every skipped root page instance while publishing the readable root | deferred | `IndexBuilder` (U8) and the Rust `IndexHarness` (T1) are ported. The test is assigned to `tests-index-build`. Asserts `primaryPage.contentHash` against `CitationFactory.contentHash` of the new primary page bytes. |
| domain/service/ProposalServiceTest.kt | rebase of a CONFLICTED edit re-pins base+diff over the intervening bytes; proposed_content unchanged; status PENDING | service/proposal_service::rebase_of_a_conflicted_edit_re_pins_base_diff_over_the_intervening_bytes_proposed_content_unchanged_status_pending | ported in round 6 U5; asserts the stored `baseHash` against `CitationFactory.contentHash` |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | same-path create waits behind a gated old explicit swap and then indexes successfully | deferred | Needs `SearchRetirementWorld` (T1; its scenario fixture is not ported; Fts5SearchProvider, SearchDb and the SQL repositories are available in plainbase-store). Asserts `contentHash` against the world's `CitationFactory` |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | a creator reclaim before whole-set capture leaves the retained old row until creator publication | deferred | Same blockers. Asserts `contentHash` against the world's `CitationFactory` |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | a post-capture creator fails both index attempts and dirty reconciliation restores the reclaimed page | deferred | Same blockers. Asserts `contentHash` against the world's `CitationFactory` |
| domain/service/SearchRetirementRecoveryTest.kt | restored old search rows survive failed delivery, then explicit search-only cleanup | deferred | Needs `SearchRetirementWorld` (T1), not ported. Asserts `contentHash` against the world's `CitationFactory` |
| domain/service/SearchRetirementTargetedTest.kt | a stale authorized edit remains dirty until same-path reclaim, then reconciles | deferred | Needs `SearchRetirementWorld` (T1), not ported. Asserts `contentHash` against the world's `CitationFactory` |
| domain/service/SearchRetirementTargetedTest.kt | a live targeted write surfaces a point-authority failure and recovers without a whole read | deferred | Same blockers. Asserts `contentHash` against the world's `CitationFactory` |
| domain/service/SearchRetirementTargetedTest.kt | a proof from the post-CAS hook clears the dirty row and targeted refusal does not recreate it | deferred | Same blockers. Asserts `dirtyHashInHook` and `contentHash` against the world's `CitationFactory` |
| domain/service/WritePipelineReconcileTest.kt | a post-write failure yields WrittenButUnindexed, with the bytes on disk and a write-ahead mark | deferred | Asserts `newHash` and `expectedHash` against `CitationFactory.contentHash`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/WritePipelineReconcileTest.kt | a no-write conflict after a prior WrittenButUnindexed restores the prior dirty row intact | deferred | Same blockers. Asserts `expectedHash` and the reindexed hash against `CitationFactory.contentHash` (`hashB`). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/WritePipelineReconcileTest.kt | reconcile reindexes a matching-hash page and clears it, leaving a drifted page marked | deferred | Same blockers. Asserts the reindexed `contentHash` against `CitationFactory.contentHash`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/WritePipelineTest.kt | a matching base_hash writes bytes verbatim and reflects in the snapshot | deferred | Asserts `newHash` and the reindexed `contentHash` against `CitationFactory.contentHash`. `WritePipeline` (round 6 U9), `LocalContentStore`, `NoOpHistoryProvider` and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-write-search-db` and has yet to be ported. |
| nativeTest/domain/service/WritePipelineNativeTest.kt | a matching-hash save writes bytes verbatim and reports Written | deferred | Asserts `newHash` against `CitationFactory.contentHash`. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on its own graph of real adapters in the native image (`LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader`, the SQLDelight repositories), which the testkit provides (T1). |
| nativeTest/frameworks/search/SearchRetirementWiringNativeTest.kt | after-capture reclaim waits for old swap then publishes through real create in-image | deferred | Asserts `contentHash` against the graph's `CitationFactory`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | the P1b apply-decision core + apply-rebase DTOs are native-proven (dispositionOf + reflection-free round-trip) | `service::apply_disposition::tests::the_p1b_apply_decision_core_apply_rebase_dtos_are_native_proven_disposition_of_reflection_free_round_trip` | Ported with the original inputs. `Written` preserves commit `c`, `Conflict` preserves a null `currentPath`, and `AlreadyExists("guides/x.md")` reports `create_path_taken`. The [protocol ledger](../protocol/protocol.md#request-and-response-dtos) records the DTO byte witnesses. |
| frameworks/ktor/VerbatimMarkdownTest.kt | markdown round-trips a BOM + CRLF file verbatim, and content_hash covers the raw bytes | deferred | Needs the REST harness (`restTest`, T3), not ported. Asserts the response `content_hash` against an independent SHA-256 over the raw bytes, BOM included: the Kotlin pin of the BOM rule that `citation_factory::content_hash_is_sha256_hex_of_the_raw_bytes_bom_included` reproduces on a shorter file |
| frameworks/ktor/SnapshotCoherenceTest.kt | an on-disk edit after the index build changes nothing until rescan: markdown, html, and hash stay matched | deferred | Needs the REST harness (`restTest`, T3), not ported. Asserts the page and html `content_hash` and the page-level citation `content_hash` against an independent SHA-256 of the indexed text |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (deploy-guide) | deferred | Needs the REST harness (T3), not ported. Asserts `content_hash` against `RestGolden.contentHashOf` (an independent SHA-256), and the page-level citation's `heading_id` and `commit` null. Its citation `uri` row is in `ledger/domain/page.md` |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (index.md) | deferred | Same blocker. The golden's `content_hash` is `RestGolden.contentHashOf` |
| frameworks/ktor/RestGoldenTest.kt | an UPPERCASE {id} path parameter resolves to the same page; the response carries lowercase | deferred | Same blocker. The golden's `content_hash` is `RestGolden.contentHashOf` |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/by-path/{path} returns the IDENTICAL shape and values as by-id | deferred | Same blocker. The golden's `content_hash` is `RestGolden.contentHashOf` |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id}/html matches the frozen golden (html markup itself is non-frozen) | deferred | Same blocker. The golden's `content_hash` is `RestGolden.contentHashOf` |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen sentinel single-hit golden (score-normalized) | deferred | Needs the search route and the REST harness (T3), not ported. The golden's hit `content_hash` is `RestGolden.contentHashOf` of the fixture file |
| frameworks/ktor/ReadGoldenTest.kt | page-metadata.json: a get_page_metadata projection (id/path/url/content_hash/commit/title/headings) | deferred | Needs the metadata route and the REST harness (T3), not ported. The golden's `content_hash` is the file's private `contentHashOf` (:107), an independent SHA-256 |
| frameworks/ktor/DiscussionRoutesTest.kt | real HTTP writes publish immediately and preserve mutation nulls | deferred | Needs the discussion routes and the REST harness (T3), not ported. Asserts the indexed `page.contentHash` equals `RestGolden.contentHashOf` of the file (:811-812) |
| frameworks/ktor/HistoryCitationTest.kt | GET /pages/{id} carries a normalized non-null commit in Git mode | deferred | Needs the REST harness and the Git history provider, not ported. Asserts the page-level citation `commit` is a SHA, the page's commit that `pageLevel` copies |
| nativeTest/frameworks/ktor/RestApiNativeTest.kt | rest surface serves page json, tree, error envelope, and permalink natively | deferred | Needs the REST routes in the native image, not ported. Asserts the page-level citation's `page_id` (:56) |
| acceptance/ForeverApiGoldenSuite.kt | PB-REST-1: the REST snapshot corpus (8 frozen-shape tests) | deferred | Reruns `RestGoldenTest` through `SelectedSuite`; its rows are above |
| acceptance/ForeverApiGoldenSuite.kt | PB-SEARCH-1: the search snapshot corpus (5 frozen-shape tests, score-normalized) | deferred | Reruns `SearchGoldenTest`; its row is above |
| acceptance/ForeverApiGoldenSuite.kt | PB-READ-2: validate_links (broken + clean) + get_page_metadata wire shapes are frozen (3 cases) | deferred | Reruns `ReadGoldenTest`; its page-metadata row is above |
| acceptance/ForeverApiGoldenSuite.kt | PB-WRITE-1: the write snapshot corpus (13 tests; raw round-trip, 409/422 split, present-null commit, 201 create id+url + url-divergence, unindexed-create url:null, loser permalink fallback, P5 PUT degrade 202 DTO + C1 create degrade 202 DTO) | deferred | Reruns `WriteGoldenTest`; its rows are above |
| domain/service/ProposalServiceTest.kt | apply: Written -> Applied; the row is APPLIED with the commit | service/proposal_service::apply_written_applied_the_row_is_applied_with_the_commit | ported in round 6 U5; asserts the `Applied` outcome and its commit, the `dispositionOf` result for `Written` |
| domain/service/ProposalServiceTest.kt | apply: WrittenButUnindexed -> Applied + reindexDeferred; applied_commit null + status_reason reindex_deferred | service/proposal_service::apply_written_but_unindexed_applied_reindex_deferred_applied_commit_null_status_reason_reindex_deferred | ported in round 6 U5; asserts `reindexDeferred` and a null commit, the `dispositionOf` result for `WrittenButUnindexed` |
| domain/service/ProposalServiceTest.kt | apply: Conflict (drift) -> Conflicted (rebasable) | service/proposal_service::apply_conflict_drift_conflicted_rebasable | ported in round 6 U5; asserts the `Conflicted` branch |
| domain/service/ProposalServiceTest.kt | apply: idempotent-replay Conflict (currentHash == hash(proposed)) -> Applied, not Conflicted | service/proposal_service::apply_idempotent_replay_conflict_current_hash_hash_proposed_applied_not_conflicted | ported in round 6 U5; asserts the idempotent-replay branch: a `Conflict` whose `currentHash` is the proposed hash gives `Applied` |
| domain/service/ProposalServiceTest.kt | apply: Unreadable -> Failed with the STABLE status_reason 'unreadable' (no raw cause) | service/proposal_service::apply_unreadable_failed_with_the_stable_status_reason_unreadable_no_raw_cause | ported in round 6 U5; asserts the reason and `status_reason` `unreadable` |
| domain/service/ProposalServiceTest.kt | apply: UnsupportedEdit -> Failed | service/proposal_service::apply_unsupported_edit_failed | ported in round 6 U5; asserts `Failed` with a reason containing `unsupported_edit` |
| domain/service/ProposalServiceTest.kt | apply of a CREATE claims APPLYING + drives the writer; each create-reachable WriteOutcome maps to its terminal | service/proposal_service::apply_of_a_create_claims_applying_drives_the_writer_each_create_reachable_write_outcome_maps_to_its_terminal | ported in round 6 U5; asserts the six create-reachable outcomes, including the reasons `create_path_taken`, `create_slug_conflict`, `create_invalid_location` and `unreadable` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | apply-time drift -> 409 conflicted (code=conflicted + current_hash); the proposal is CONFLICTED (rebasable) | deferred | Needs the proposal routes and the REST harness (T3), not ported; `ProposalService` is ported (U5). Asserts the `Conflicted` branch and its `current_hash` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | idempotent-replay -> 200 applied: the disk already equals proposed_content (a one-byte diff would conflict) | deferred | Same blockers. Asserts the idempotent-replay branch through the real write pipeline |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | IdMismatch edit-apply -> 422 apply_failed; the proposal is FAILED + status_reason 'unsupported_edit: id' | deferred | Same blockers. Asserts the exact `unsupported_edit: id` text on the row and on `get_change` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | WrittenButUnindexed -> 200 applied + reindex_deferred; applied_commit null; dirty page heals at next reconcile | deferred | Same blockers. Asserts `reindexDeferred` and `status_reason` `reindex_deferred` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | Unreadable -> Failed + status_reason 'unreadable', no FS leak (fake MutatingFacade at the facade boundary) | deferred | Same blockers. Asserts `status_reason` `unreadable` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | terminal create FAILED surfaces create_path_taken on get_change (a second create over an occupied path) | deferred | Same blockers. Asserts `status_reason` `create_path_taken` |
| frameworks/ktor/WriteRouteTest.kt | a stale If-Match after another save is 409 content_changed with current_* and no clobber | deferred | Needs the unported HTTP harness and route composition. `LocalContentStore` reads, guarded writes and watches are ported; see `ledger/fs/filesystem.md` and `local_content_store::watch_tests::the_content_store_trait_delegates_reads_and_guarded_mutations`. Asserts `current_hash` against `CitationFactory.contentHash` (`hPrime`, :131, :143) |
| frameworks/ktor/WriteRouteTest.kt | a retried PUT with a stale If-Match but identical on-disk bytes is a 200 no-op, not 409 | deferred | Same blockers. Asserts `content_hash` against `CitationFactory.contentHash` (`hPrime`, :230, :240) |
| frameworks/ktor/WriteRouteTest.kt | a buffer whose frontmatter id differs from (or removes) the path-param id is 422 id_change_unsupported | deferred | Same blockers. Asserts the `content_hash` of a buffer holding an invalid UTF-8 byte against `CitationFactory.contentHash` of the raw bytes (`cHash`, :281, :288) |
| frameworks/ktor/WriteRouteTest.kt | a byte-identical PUT of a page whose on-disk id is QUOTED is 200, not a false 422 | deferred | Same blockers. Asserts `content_hash` against `CitationFactory.contentHash` of the unchanged bytes (`hBase`, :304, :314) |
| frameworks/ktor/WriteGoldenTest.kt | write-conflict-content-changed.json: a 409 drift carries reason + current_* (structural) | deferred | Needs the HTTP harness (T3) and `Fixtures`, not ported. The golden's `current_hash` is `CitationFactory.contentHash` (:232) |
| frameworks/ktor/WriteGoldenTest.kt | write-conflict-content-changed.json: a current_content with quotes and backslashes round-trips | deferred | Same blockers. The golden's `current_hash` is `CitationFactory.contentHash` (:273) |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | retry-honesty (composed REST, object backend): after the client's own write is DURABLE at the bucket but the mirror is behind (the post-Q8b state), a stale-baseHash retry surfaces a 409 whose current_content == the client's OWN durable submission - not the stale mirror bytes | deferred | Needs unported `ObjectContentStore` CAS with authoritative read-back and the HTTP harness (T3). Asserts `current_hash` against `CitationFactory.contentHash` (:133) |
| frameworks/filesystem/LocalDiscussionStoreTest.kt | a second create of the same id is exists | plainbase-fs `local_discussion_store::tests::a_second_create_of_the_same_id_is_exists` | Checks exclusive creation, exact version tokens against `CitationFactory.content_hash`, and FileAtomics link order. |
| domain/service/DiscussionAnchorMatchesTest.kt | a computed match carries actual bytes hash rather than the stale index hash | deferred | Uses `DiscussionDb` and `JdbcDiscussionRows` and still needs the `DiscussionStore` trait impl for `LocalDiscussionStore`. Marker creation, stamp and read exist as inherent methods. Asserts the match's `pageHash` differs from `CitationFactory.contentHash` of the old bytes (:69). `AnchorMatches` is ported. |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache hit reuses its match without reading page bytes | deferred | Same blockers. Asserts `pageHash` equals `CitationFactory.contentHash` (:99); `PageBytes.of` computes its own SHA-256, so this cross-checks the two |
| domain/service/DiscussionAnchorMatchesTest.kt | a new comment keeps the cached match | deferred | Same blockers. Asserts the cached `pageHash` equals `CitationFactory.contentHash` (:173) |
| domain/service/DiscussionAnchorMatchesTest.kt | a reattach on an unchanged page recomputes | deferred | Same blockers, plus `replace`. Asserts the cached `pageHash` equals `CitationFactory.contentHash` (:208) |
| domain/service/DiscussionAnchorMatchesTest.kt | a page edit invalidates | deferred | Same blockers. Asserts the cached `pageHash` equals `CitationFactory.contentHash` of the edited bytes (:233) |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache miss matches once and stores the marker hash | deferred | Same blockers, plus `replace`. Asserts the cached `pageHash` equals `CitationFactory.contentHash` (:267) |

Rust-only tests (no Kotlin counterpart):

- `service/citation_factory::content_hash_is_sha256_hex_of_the_raw_bytes_bom_included` pins the frozen `sha256:` form on
  12 bytes (BOM, `# Title`, CRLF). The expected hash is `shasum -a 256` over those bytes. Kotlin's `contentHash` has no unit
  test of its own; `VerbatimMarkdownTest` pins the same rule through HTTP (row above).
- `service/citation_factory::page_level_copies_the_page_identity_and_commit_and_takes_the_hash_argument` pins `pageLevel`, which
  the REST page payloads assert (rows above): root, page id and path copied, no heading id, the page's commit (`Some`, then
  `None`), and the hash argument rather than the page's own `content_hash`. Seen red with `page.content_hash` in place of the
  argument.
- `service/proposal_service::synthetic_email_is_the_pinned_template_for_empty_and_non_ascii_parts` pins the template on empty
  parts and non-ASCII text, which the Kotlin tests do not cover directly.

`content_hash` and `synthetic_email` were also compared with the compiled Kotlin (`CitationFactory.contentHash`,
`ProposalServiceKt.syntheticEmail`, kotlin-stdlib 2.4.20) by a one-off JVM oracle outside the repository: 12 byte inputs (empty,
a BOM alone, BOM plus `# Title` CRLF, `é`, invalid UTF-8, all 256 byte values, `@. \t\n`, a NUL, an astral character, 55, 56
and 64 bytes) and 11 string pairs (empty parts, non-ASCII, `@`, `.` and whitespace inside either part, U+FEFF, NUL, U+0085,
U+00A0, U+0130, U+00DF, a part that already ends in `.plainbase.local`). All 23 outputs were byte-identical.

Left out (fixture use; not rows):

- `CitationFactory()` built only as a constructor argument of a harness or a service: `IndexBuilderNativeTest.kt:61`,
  `AdoptionPassTest.kt:727`, `IndexPublicationStateTest.kt:211`, `WritePipelineTest.kt:53` (its `val citations`).
- `contentHash(...)` passed as an input: base hashes and `If-Match` headers in the route tests, anchors in
  `DiscussionWriterGitTest.kt` (:319, :363, :619, :807, :810), the purge version at `LocalDiscussionStoreTest.kt:682`, and the
  DTO fields `ProposalGoldenTest.kt` builds (:52, :165-168) for a wire-shape golden that substitutes the same value.
- Proposal applies whose `Applied` or `Conflicted` result is incidental to another subject (an authz decision, a race, a rebase,
  a content policy, a root pin): `ProposalApplyAuthzRouteTest.kt` "enforced: an ADMIN is ALLOWED approve (200); ...",
  "double-approve race: ...", "create-apply: ADMIN approve of a create-proposal MATERIALIZES the page; ...", "rebase ->
  re-approve applies against the new base (last-writer-wins)", and the applies in `ProposalContentPolicyTest.kt` and
  `AgentDirectCommitAuthzRouteTest.kt` (:383-410). Their test names do not name a disposition branch, and the ported
  `apply_disposition` tests cover each branch they pass through.
- `IndexCollaboratorAuthorityTest.kt`: the source inventories that list `ApplyDisposition.kt|fun dispositionOf` and
  `ProposalService.kt|fun syntheticEmail` (`EXPECTED_SERVICE_NON_CLASS_DECLARATIONS`, :4463-4466) are the "service non-class
  declaration inventory" test, already recorded in this file (:26, :216, :596, :892). The "passive schema" row at :726
  already records the reflection that names `SourceScan`. No new row.
- `DiscussionRoutesTest.kt:1184` and `SearchRetirementBacklogTest.kt:97` read a page's `contentHash` property. The same rule
  covers any check that compares two server outputs (an `ETag` header against the body's `content_hash`, a stored hash against
  the indexed page's): neither side is computed by the test.
- A `contentHash` fixture value that only round-trips: `ServerRunTest.kt:1718` (a base hash read back from the command and
  the row), `GuardedDiscussionFacadeTest.kt:102` (a page built with that hash, read back at :117).
- The sweep behind these lists: every `contentHash(` call in both test trees, classified by whether an assertion uses it within
  three lines, every `"key" to ...contentHash(` golden substitution, and every `val x = ...contentHash(` whose variable a later
  `shouldBe`, `shouldNotBe` or golden substitution in the same test reads.
- Literal identities that are not `synthetic_email` output: `GitForegroundSettingsTest.kt:262`, `:265` (`test@plainbase.local`
  environment), `WritePipelineTest.kt:411-412` (`CommitIdentity` arguments), `GitAbsenceOracleNativeTest.kt:206` (a
  `CommitIdentity` constant).

## DiscussionFullReads and SyncedDiscussionIndex

`discussion_full_reads.rs` and `synced_discussion_index.rs`. Found by `rg` over both test trees for
`DiscussionFullReads`, `SyncedDiscussionIndex`, `withFullRead`, `withNarrowed`, `withPermit` and `fullReads`, then each
use read. Homes: `DiscussionDb`, `JdbcDiscussionRows` and `DiscussionBoot` are main code in `frameworks/discussion`
(`plainbase-store`); `LocalDiscussionStore` is `frameworks/filesystem` (`plainbase-fs`); `DbFaults` and `DiscussionWorld`
are test harnesses under `server/src/test/kotlin/com/plainbase/frameworks/discussion/`, whose Rust home is the T2
testkit (round6-plan section 5); the Koin module becomes the composition root in `plainbase-cli`. Nothing in the Rust server interrupts threads.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/DiscussionFullReadsTest.kt | full reads never overlap | `discussion_full_reads::tests::full_reads_never_overlap` | ported: root `docs`, the same id, 2 threads, 5 s waits, peak 1 |
| domain/service/DiscussionFullReadsTest.kt | narrowed reads never exceed eight | `discussion_full_reads::tests::narrowed_reads_never_exceed_eight` | ported: 10 threads, 5 s waits, the 200 ms negative wait, peak 8 read before release |
| domain/service/DiscussionUnsyncedTest.kt | an unsynced page discussion count is refused before reading marker files | deferred | `LocalDiscussionStore` (`plainbase-fs`), `DiscussionDb` and `JdbcDiscussionRows` (`plainbase-store`) are ported. The `withDiscussionIndexFixture` equivalent still needs T2 discussion world wiring. The test is assigned to `tests-discussion-reparse`. `synced_discussion_index::tests::an_unsynced_count_is_refused_before_any_row_or_store_call` covers reason `unsynced`, no store read, no `pageCount` and still unsynced over fakes. The `.plainbase/discussions` directory check needs the real store. |
| domain/service/DiscussionUnsyncedTest.kt | a direct publish of a failed read throws without publish failed | deferred | same fixture, T2. The fake half (an error, no `apply`, still synced) is `synced_discussion_index::tests::a_failed_read_is_an_error_with_its_cause_and_publishes_nothing`; the empty `row` read needs `JdbcDiscussionRows` |
| domain/service/DiscussionUnsyncedTest.kt | a page count database failure enters unsynced and surfaces as a discussion read failure | deferred | `JdbcDiscussionRows` (`plainbase-store`) and `LocalDiscussionStore` (`plainbase-fs`) are ported. The T2 integration test still needs the `DbFaults` SQLite read-failure fixture and is assigned to `tests-discussion-reparse`. `synced_discussion_index::tests::a_page_count_failure_enters_unsynced_with_its_text_and_keeps_the_cause` checks the root and transition to unsynced over fakes. |
| domain/service/DiscussionUnsyncedTest.kt | a non scope root is refused by the discussion index | deferred | same fixture, T2. Kotlin asserts an `IllegalArgumentException`; the fake half asserts `RootStoreError::Other` holding `DiscussionSyncStateError` with the same message, and no write: `synced_discussion_index::tests::a_root_outside_the_scope_is_refused_by_publish_before_the_write` |
| domain/service/DiscussionUnsyncedTest.kt | publishing reads under the writer lock | deferred | asserts `DiscussionDb.writeLock.isHeldByCurrentThread` (`plainbase-store`), T2. The fake half is `synced_discussion_index::tests::publish_reads_after_the_stamp_under_the_write_lock_and_the_full_read_permit` |
| domain/service/DiscussionUnsyncedTest.kt | publishing reads the files once | deferred | `writeReadableDiscussion` writes through `LocalDiscussionStore` (`plainbase-fs`), T2. The fake half, over an absent read instead of a readable discussion, is `synced_discussion_index::tests::publish_calls_the_read_once_and_drops_the_match_when_the_marker_changed` |
| domain/service/DiscussionWriterTest.kt | a post-write publish failure turns the root unsynced once | deferred | needs the fixture's `LocalDiscussionStore` (`plainbase-fs`) and `DiscussionDb` (`plainbase-store`), and the test harness `DbFaults` (T2); `DiscussionWriter` is ported (round 6 U7). The `publishFailed` half is `synced_discussion_index::tests::publish_failed_stores_the_text_of_the_publish_failure` |
| domain/service/DiscussionWriterTest.kt | an interrupted post-write publish keeps the committed result and interrupt flag | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionReadPermitLifetimeTest.kt | a detail read waits while the reparser holds raw entries through its final stamp | deferred | needs `DiscussionWorld` (T2); `DiscussionReads` is ported. The full-permit exclusion half is `discussion_full_reads::tests::full_reads_never_overlap`. Round 7 has since ported `DiscussionReparser`, so it no longer blocks this row (Round 7 discussion internals). |
| frameworks/discussion/DiscussionReadPermitLifetimeTest.kt | a ninth narrowed facts read waits until a raw marker is consumed | deferred | `DiscussionReads` is ported; needs `DiscussionWorld` (T2). The eight-permit half is `discussion_full_reads::tests::narrowed_reads_never_exceed_eight` |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted full reads stop detail and nested root listing without a failed summary | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted narrowed reads stop facts and the marker inside a page visit | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted JDBC reader acquisition stops indexed queries before file fallback | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted anchor marker permit stops before cache work | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/AnchorPrecomputeTest.kt | cancelled marker permit clears running work without scheduling a retry | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a re-parse racing a comment write never outlives the write | deferred | its 100 ms negative wait asserts that the writer's `publish` blocks while the reparser holds the row write lock and the full permit (SyncedDiscussionIndex.kt:22-24), and the final row count of 2 is that `publish` running after the reparse. Needs `DiscussionWorld` (T2); `DiscussionWriter` is ported (round 6 U7). The lock half is `synced_discussion_index::tests::publish_reads_after_the_stamp_under_the_write_lock_and_the_full_read_permit`. Round 7 has since ported `DiscussionReparser`, so it no longer blocks this row (Round 7 discussion internals). |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a re-parse during a refused commit is corrected by the concurrent write | deferred | the applied counts `[2, 1]` and the final row count of 1 are the writer's `publish` applying the undone discussion after the reparse, with the match dropped because the commit was refused. Needs `DiscussionWorld` (T2); `DiscussionWriter` is ported (round 6 U7) |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | closing a blocked reparse cancels it without changing the healthy row | deviation | a Rust close lets the current reparse finish; Kotlin cuts it at the permit, so this interrupt case is not ported |
| frameworks/koin/DiscussionModuleTest.kt | the discussion index single is the synced index | deferred | asserts the Koin binding of `DiscussionIndex` to `SyncedDiscussionIndex`. Needs the composition root (`plainbase-cli`) |
| frameworks/koin/DiscussionModuleTest.kt | the boot and index share the full read limiter | deferred | asserts `DiscussionBoot.fullReads`, `SyncedDiscussionIndex.fullReads` and the `DiscussionFullReads` single are one instance; in Rust `Arc::ptr_eq` over `SyncedDiscussionIndex::full_reads()`. Needs the composition root (`plainbase-cli`) and `DiscussionBoot` (`plainbase-store`) |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `DiscussionFullReads.kt` and `SyncedDiscussionIndex.kt` (:4413, :4425). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `DiscussionFullReads` and `SyncedDiscussionIndex` (:4515, :4538). Checks the Kotlin source tree, not behavior |

Left out, read and judged to use these types only as fixtures for another subject: `publish` as setup in
`DiscussionAnchorMatchesTest.kt`, `IndexBuilderReindexTargetedTest.kt`, `DiscussionUnsyncedTest.kt` ("facts return the
same digests synced and unsynced", "a synced symlink row retains known presence while file fallback cannot establish
it"; both are `DiscussionReads` tests, with rows in the "Round 6 U2 DiscussionReads" section) and `DiscussionBootTest.kt`; a `DiscussionFullReads` handed to `DiscussionReads`, `AnchorMatches`,
`AnchorPrecompute` or `DiscussionReparser` in `DiscussionUnsyncedTest.kt`, `DiscussionReadsTest.kt`,
`DiscussionWireGoldenTest.kt`, `DiscussionHeapProbeTest.kt`, `DiscussionPageSupplierCacheTest.kt`,
`GuardedDiscussionFacadeTest.kt`, `DiscussionRoutesTest.kt`, `AnchorPrecomputeTest.kt` and the rest of
`DiscussionReparseInterleavingTest.kt`; the harnesses `DiscussionWorld.kt`, `McpDiscussionFixture.kt` and the native
`DiscussionConfigRestartNativeTest.kt`, whose row is in the DiscussionSyncState rows above. `fullReads` in
`DiscussionUnsyncedTest.kt:609`, `DiscussionReadsTest.kt:164` and `DiscussionReparseInterleavingTest.kt:288`, `:798`,
`:951`, `:1076` and `:1118` is a local counter of store reads, not this type.

Rust-only tests in this section (no Kotlin counterpart, or the fake-port half of a deferred row above). Each, and both
ported tests, was seen to fail at least once under a mutation of the line it guards (the two ported tests when the permit
was dropped at once):

- `discussion_full_reads::tests::waiting_readers_take_the_permit_in_arrival_order`: the fairness of `Semaphore(1, true)`.
  Red in two runs of an unfair mutation (any waiter takes a free permit); an unfair wake-up order is up to the OS, so
  that red is probable, not certain. The certain red for that mutation is the next test
- `discussion_full_reads::tests::a_newcomer_never_takes_a_free_permit_owed_to_an_earlier_ticket`: white-box, the test
  takes ticket 0 so the free permit is owed to it, and a newcomer must not enter within 200 ms. Red 30 of 30 when the
  wait predicate is only `available == 0`, failing on the 200 ms negative wait; green 20 of 20
- `discussion_full_reads::tests::an_acquire_wakes_the_next_ticket_while_a_narrowed_permit_is_still_free`: white-box, a
  waiter queues on ticket 1 before the holder's acquire takes ticket 0, so only the `notify_all` after a successful
  acquire can wake it while a narrowed permit is free. Red 20 of 20 with that `notify_all` removed, failing on its 5 s
  wait while the holder still holds; it cannot hang, because the holder's release also wakes the waiter. Green 20 of 20.
  A spurious condvar wake-up could let the waiter through under that mutation, so the red is near-certain, not certain
- `discussion_full_reads::tests::a_permit_comes_back_after_an_err_and_after_a_panic`: Kotlin's `finally` release
- `discussion_full_reads::tests::a_failed_full_read_returns_the_store_failure_without_running_the_block`
- `synced_discussion_index::tests::an_unsynced_count_is_refused_before_any_row_or_store_call`
- `synced_discussion_index::tests::a_synced_count_answers_from_the_rows`
- `synced_discussion_index::tests::a_page_count_failure_enters_unsynced_with_its_text_and_keeps_the_cause`
- `synced_discussion_index::tests::a_root_outside_the_scope_panics_the_page_count`: the `is_unsynced` refusal panics with
  Kotlin's message
- `synced_discussion_index::tests::a_failed_read_is_an_error_with_its_cause_and_publishes_nothing`
- `synced_discussion_index::tests::a_root_outside_the_scope_is_refused_by_publish_before_the_write`
- `synced_discussion_index::tests::publish_reads_after_the_stamp_under_the_write_lock_and_the_full_read_permit`: the
  fake's `stamp` asserts the write lock is held and the full-read permit is free, the lock order of
  SyncedDiscussionIndex.kt:22-24. Red 20 of 20 with the permit taken around `writing`, failing on the free-permit
  assertion; red 5 of 5 with the stamp read before `writing`; green 20 of 20
- `synced_discussion_index::tests::publish_calls_the_read_once_and_drops_the_match_when_the_marker_changed`
- `synced_discussion_index::tests::a_store_failure_in_publish_keeps_its_variant_and_releases_the_permit`: a stamp
  `Unavailable`, a read `Io` and a read `Unavailable` keep their variant
- `synced_discussion_index::tests::a_rows_failure_in_publish_is_other_with_the_persistence_text_and_its_source`: an
  `apply` failure and a failed lock call
- `synced_discussion_index::tests::publish_failed_stores_the_text_of_the_publish_failure`: D3 rule 8
- `synced_discussion_index::tests::publish_failed_swallows_a_scope_refusal_and_a_panicking_callback`

## Round 6 U1a

This unit adds `AbsenceClassifier` (`absence_classifier.rs`), `WriteClass` and `RootedResource` (`write_class.rs`),
`ProposalBaseReader` (`proposal_base_reader.rs`), `DiscussionAction` and `GrantMint` (`policy_service.rs`) and
`ReliedOn` (`discussion_writer.rs`). The grant rows are in `principal.md`, the `ContentStore` rows in `content.md` and the
`DiscussionPageSource` rows in `discussion.md`.

Found by `rg` over both test trees for `AbsenceClassifier`, `requireVerifiedAbsence`, `absenceAt`, `absenceOfId`,
`.classify(`, `WriteClass`, `RootedResource`, `.audit`, `ProposalBaseReader`, `DiscussionAction`, `auditAction` and
`ReliedOn(`, then each hit read for whether its assertion is on this unit's output.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/AbsenceClassifierTest.kt | the classifier decides on the INDEX and on nothing else: bound -> AbsenceUnknown, unbound -> ConfirmedAbsent | `absence_classifier::tests::the_classifier_decides_on_the_index_and_on_nothing_else_bound_absence_unknown_unbound_confirmed_absent` | ported, same inputs and expected values, over the in-memory `MemIdMap`. The Kotlin `world` also builds a `LocalContentStore` and an IndexHarness, but this test reads only `world.idMap` (`bind`, then `classify` and `absenceAt`), so the app-DB id map is its only adapter. This narrows the coordinator's "defer AbsenceClassifierTest to T1" to the two tests below that need more |
| domain/service/AbsenceClassifierTest.kt | a hidden durable target is absent even when a stale store can still return its bytes | `absence_classifier::tests::a_hidden_durable_target_is_absent_even_when_a_stale_store_can_still_return_its_bytes` | ported, same reasoning; the hidden policy is `ContentPathPolicy::create` with three always-false rules, as at AbsenceClassifierTest.kt:67-71 |
| domain/service/AbsenceClassifierTest.kt | reconcile KEEPS an interrupted save's recovery row on an unverified absence - it is USER CONTENT | deferred | asserts the dirty row survives `reconcileDirtyPages`. `WritePipeline` (round 6 U9) and `IndexHarness` (T1) are ported. The harness provides a real tree through `LocalContentStore`, the builder and the SQLDelight dirty-page journal. This test is assigned to `tests-absence-adoption` and has yet to be ported. |
| domain/service/AbsenceClassifierTest.kt | adopt ABORTS on an unverified absence - it writes ids into the operator's own files, and it will not guess | deferred | also a row under "D3 error types". `LocalContentStore` and the SQLDelight id map (T1) are ported. The Kotlin `livePathOf` lookup has a single-claimant equivalent in the Rust id-map tests. This test is assigned to `tests-absence-adoption` and has yet to be ported. Pinned over fakes by the Rust-only `adoption_pass::tests::adopt_aborts_on_an_unverified_absence_it_writes_ids_into_the_operators_own_files_and_it_will_not_guess`. See `## Round 7 AdoptionPass` |
| domain/service/IndexSnapshotAssemblerTest.kt | should preserve an unread incumbent and publish a fresh peer on a complete walk | deferred | among its assertions, `classify(unread, NoBytes)` is `AbsenceUnknown` after the pass (:93). `IndexSnapshotAssembler` (U3), `IndexBuilder` (round 6 U8) and `IndexHarness` (T1) are ported. This test is assigned to `tests-index-build` and has yet to be ported. |
| domain/service/GitAbsenceConvergenceTest.kt | a deletion without an ancestral checkpoint or epoch remains limbo after re-inclusion | deferred | the row under "D3 error types" (`requireVerifiedAbsence` throws at :225). Needs `IndexBuilder` (U8) and `AbsenceWorld` (T1). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on AbsenceWorld (T1). |
| frameworks/ktor/RootPolicyAuthzMatrixTest.kt | 10/15. a denied write audits the ROOTED resource; an UNROOTED target keeps the BARE id (no golden churn) | deferred | asserts both `RootedResource.audit` arms in written audit rows (`open:{id}` and the bare id, :463, :466). Needs the multi-root REST harness (T3). The guarded save path, which writes both audit forms, is ported in `guarded_mutating_facade.rs`. The format alone is `write_class::tests::a_rooted_resource_audits_as_root_colon_resource_and_an_unrooted_one_as_the_bare_resource` |
| domain/service/DiscussionPolicyTest.kt | null-root missing facts preserve caller permissions without consulting topology | `policy_service::tests::null_root_missing_facts_preserve_caller_permissions_without_consulting_topology` | also asserts the audit row's resource equals `resource.audit` for a null root (:342). Ported in round 6 U6 |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | its expected list also names `WriteClass`, `RootedResource`, `ProposalBaseReader`, `DiscussionAction`, `ReliedOn` and `AbsenceClassifier`. The row under "D3 error types" covers it: it checks the Kotlin source tree, not behavior |

Left out, read and judged to need no row:

- Tests that pass `AbsenceClassifier`, a `ProposalBaseReader` fake, `WriteClass`, `RootedResource`, `DiscussionAction` or
  `ReliedOn` to a different subject: PolicyServiceTest, DiscussionPolicyTest and CheckApproveMatrixTest (U6), ProposalServiceTest
  (U5), DiscussionWriterTest, DiscussionWriterTestSupport, DiscussionAnchorMatchesTest and DiscussionWriterGitTest (U7),
  UnreadPageIsNotAbsentTest, IndexBuilderReindexTargetedTest and IndexBuilderCheckpointTest (U8), the harnesses
  (IndexHarness, RestHarness, MultiRootRestHarness, AuthRouteHarness, McpHarness, McpDiscussionFixture, DiscussionWorld,
  NativeRestWiring, ContentPolicyTestConstructors), the facade and route suites (GuardedDiscussionFacadeTest, which mocks the
  classifier with MockK, DiscussionRoutesTest, EditProposalRootPinTest, RootPinRestTest, AmbiguousPageIdWireTest,
  WriteAuthzOrderAndAuditOnceTest, GuardedApplicationFactoryTest, ProposalContentPolicyTest, ProposalRouteTest,
  ProposalAuthzRouteTest, ProposalApplyAuthzRouteTest), the discussion framework suites (DiscussionWireGoldenTest,
  DiscussionPageSupplierCacheTest, DiscussionHeapProbeTest, DiscussionBootTest), `LocalContentStoreRootLossNativeTest`
  and the Koin and composition suites (IndexModuleWiringTest, DiscussionConfigWiringTest, RuntimeCompositionArchitectureTest).
- Tests that assert an audit row's `resource` string (`docs:...`, a bare id or path): their subject is which root, or none,
  the facade or route resolves before it calls the gate, and the gate's audit write. Found by
  `rg -n "resource shouldBe|resource\.startsWith|\.resource ==" server/src/test/kotlin`: PolicyServiceTest :134, :147,
  CheckApproveMatrixTest :66, AgentDirectCommitAuthzRouteTest, McpDiscussionTest, GuardedDiscussionFacadeTest,
  WriteAuthzOrderAndAuditOnceTest :126, FacadeGuardTest :89 and DiscussionRoutesTest. The `{root}:{resource}` format they rely
  on is pinned by the Rust-only test below, and end to end by the RootPolicyAuthzMatrixTest row above.

Rust-only tests in this unit (no Kotlin counterpart), each for an `Err` path, a D3 site or a rule read from the Kotlin
source:

- `absence_classifier::tests::read_classifies_each_scanned_file_and_passes_a_store_io_failure_through_as_io`: every
  `StoreRead` arm through `read`, and a store `Io` stays `Io` (D3 rule 1). Seen red when `read` mapped the store error to
  `Other`
- `absence_classifier::tests::read_turns_an_id_map_failure_into_other`: the id map's `StoreError` becomes `Other` with its
  text (D3 section 3)
- `absence_classifier::tests::read_asks_the_store_first_even_for_a_hidden_target`: the store read runs before the
  classification, as Kotlin evaluates it (AbsenceClassifier.kt:55). Seen red when `read` checked the policy first
- `absence_classifier::tests::absence_at_skips_the_id_map_for_a_hidden_target_and_otherwise_returns_its_failure`
- `absence_classifier::tests::absence_of_id_is_limbo_only_for_a_visible_binding_in_that_root`
- `absence_classifier::tests::require_verified_absence_refuses_a_bound_page_the_snapshot_lacks`: the subject is the bare id
  (AbsenceClassifier.kt:100, the primary constructor). Seen red when it used the rooted path
- `absence_classifier::tests::require_verified_absence_is_rooted`. Seen red when the snapshot check ignored the root
- `absence_classifier::tests::require_verified_absence_carries_an_id_map_failure_as_internal`
- `write_class::tests::each_write_class_names_its_action_and_every_one_is_gated_by_editable`
- `write_class::tests::a_rooted_resource_audits_as_root_colon_resource_and_an_unrooted_one_as_the_bare_resource`
- `policy_service::tests::every_discussion_action_audits_as_discuss_except_purge`
- `proposal_base_reader::tests::the_port_is_object_safe`

The `absence_classifier.rs` tests module also holds two `pub(crate)` fakes for later units: `FakeContentStore` (a scan of
every scripted path, classified reads scripted per path as bytes, `RootDown` or an `Io` message, a read counter; every other
operation an `Err`, or a panic for the infallible `list` and `stat`) and `MemIdMap` (live bindings with `find`,
`binding_in_root` and a `bind` that displaces nobody; every other query an `Err`; `MemIdMap::failing` fails every call).

## Round 6 U2 DiscussionReads

`service/discussion_reads.rs`. Found by `rg` over `server/src/test/kotlin/` and `server/src/nativeTest/kotlin/` for
`DiscussionReads`, `pageDiscussions`, `rootDiscussions`, `DiscussionClaim`, `DiscussionFacts`, `DetailPage` and the
`reads.facts`/`claim`/`detail` calls, then each use read (the native tree has none). Blockers:
`withDiscussionIndexFixture` (DiscussionUnsyncedTest.kt:652-669) builds `LocalDiscussionStore` (`plainbase-fs`) and
`DiscussionDb` with `JdbcDiscussionRows` (`plainbase-store`); `DiscussionWorld`, `DbFaults` and DiscussionBootTest's
`BootWorld` are test harnesses under `server/src/test/kotlin/com/plainbase/frameworks/discussion/`, whose Rust home is
the T2 testkit; nothing in the Rust server interrupts threads. A "fake half" is a Rust-only test that makes the Kotlin test's assertions over
in-test fakes of the two ports; it does not port the Kotlin test.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/DiscussionUnsyncedTest.kt | post then an immediate list and detail are served from the files | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::files_serve_an_immediate_root_list_page_list_and_detail` |
| domain/service/DiscussionUnsyncedTest.kt | detail reads the files on a synced root even when the index says incomplete | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::detail_reads_the_files_when_the_row_says_incomplete` |
| domain/service/DiscussionUnsyncedTest.kt | an unreadable database serves facts and lists from the files | deferred | `withDiscussionIndexFixtureAndDbPath` and `DbFaults`, T2. Fake halves, each for both `RowReadError` variants: `discussion_reads::tests::a_rows_failure_in_a_claim_enters_unsynced_with_its_text_and_answers_from_the_files`, `discussion_reads::tests::a_page_rows_failure_enters_unsynced_with_its_text_and_lists_from_the_files`, `discussion_reads::tests::a_root_rows_failure_enters_unsynced_with_its_text_and_lists_from_the_files` |
| domain/service/DiscussionUnsyncedTest.kt | facts keep known degraded states and reserve unknown for failed or symlinked reads | deferred | `withDiscussionIndexFixture` and real symlinks, T2. Fake half: `discussion_reads::tests::a_files_claim_keeps_known_degraded_states_and_reserves_unknown_for_failed_and_symlinked_reads` |
| domain/service/DiscussionUnsyncedTest.kt | facts return the same digests synced and unsynced | deferred | `withDiscussionIndexFixture`, T2; its rows come from `SyncedDiscussionIndex.publish` over `JdbcDiscussionRows`. Fake half, with the rows `RowDerivation` derives from the same files: `discussion_reads::tests::facts_from_derived_rows_equal_facts_from_the_files` |
| domain/service/DiscussionUnsyncedTest.kt | a synced symlink row retains known presence while file fallback cannot establish it | deferred | `withDiscussionIndexFixture`, a real symlink and `publish` into `JdbcDiscussionRows`, T2. No fake half: the synced arm returns the row's own state (`discussion_reads::tests::a_synced_claim_answers_from_the_row_and_its_comment_entry`) and a symlinked file read answers `Unknown` (the degraded-states fake half above) |
| domain/service/DiscussionUnsyncedTest.kt | a failed detail read throws | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::a_failed_detail_listing_is_a_discussion_read_failure` |
| domain/service/DiscussionUnsyncedTest.kt | a root lost mid read propagates | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::a_lost_root_in_detail_propagates_and_a_store_error_is_a_read_failure_with_its_text` |
| domain/service/DiscussionUnsyncedTest.kt | a failed or partial visit is never served | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::a_failed_symlinked_or_lost_visit_is_never_served` |
| domain/service/DiscussionUnsyncedTest.kt | a degraded root listing shows a failed id as failed | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::a_failed_full_read_is_a_failed_summary_and_a_lost_root_fails_the_list` |
| domain/service/DiscussionUnsyncedTest.kt | a symlinked marker is rejected during a page listing | deferred | `withDiscussionIndexFixture` and a real symlink, T2. Fake half (a `Symlinked` marker read): `discussion_reads::tests::a_marker_read_error_inside_a_page_visit_is_a_read_failure_or_a_lost_root` |
| domain/service/DiscussionUnsyncedTest.kt | a degraded page list is bounded and keeps the keep rule | deferred | `withDiscussionIndexFixture`, T2. Fake half with the same inputs and expected values: `discussion_reads::tests::a_degraded_page_list_is_bounded_and_keeps_the_keep_rule` |
| domain/service/DiscussionUnsyncedTest.kt | a marker read failure does not hide an unknown page | deferred | `withDiscussionIndexFixture`, T2. Fake half, which also checks the `DiscussionStore::visit` caller obligation: `discussion_reads::tests::a_marker_failure_inside_a_page_visit_stops_the_walk_and_skips_the_full_reads` |
| domain/service/DiscussionUnsyncedTest.kt | an unreadable marker without a page is omitted from degraded page results | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::a_marker_without_a_page_and_an_incomplete_discussion_are_listed_on_the_root_and_never_on_the_page` |
| domain/service/DiscussionUnsyncedTest.kt | a disappeared full read is omitted from degraded lists | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::a_disappeared_full_read_is_left_off_both_degraded_lists` |
| domain/service/DiscussionUnsyncedTest.kt | an unavailable root returns unknown facts and refuses lists | deferred | `withDiscussionIndexFixture`, T2. Fake half: `discussion_reads::tests::an_unavailable_root_answers_unknown_facts_and_refuses_lists_and_detail` |
| frameworks/discussion/DiscussionReadsTest.kt | indexed incomplete detail uses current files, names and count | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | detail rejects too many present comments before reading selected bodies | deferred | `DiscussionWorld`, T2. Fake half of the summary (`TooMany` listing, count 1001, no entry read): `discussion_reads::tests::a_symlinked_or_crowded_listing_reports_metadata_unreadable_with_the_row_page` |
| frameworks/discussion/DiscussionReadsTest.kt | a synced detail reads only marker and selected body while fallback validates each body | deferred | `DiscussionWorld` with its `readEntryBytes` hook, T2. Related, not a port: `discussion_reads::tests::a_detail_window_returns_the_limit_and_the_next_cursor_from_the_selected_read_and_the_stream` counts one selected read synced and one read per entry streamed |
| frameworks/discussion/DiscussionReadsTest.kt | root filter uses 200 inspected rows and advances without skipping later matches | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | degraded root listing stops file reads as soon as output limit is reached | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | degraded root filter advances after 200 nonmatching files without skipping a later hit | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | projection callback failures do not mark a synced root unsynced or retry file reads | deferred | `DiscussionWorld`, T2. Fake half: `discussion_reads::tests::an_accepts_failure_returns_unchanged_without_entering_unsynced_or_reading_files` |
| frameworks/discussion/DiscussionReadsTest.kt | a rows query failure still enters file fallback | deferred | `DiscussionWorld`, T2. Fake half: `discussion_reads::tests::a_root_rows_failure_enters_unsynced_with_its_text_and_lists_from_the_files` |
| frameworks/discussion/DiscussionReadsTest.kt | synced root listing fetches only inspected rows and one ID lookahead | deferred | `DiscussionWorld`, T2. Related, not a port: `discussion_reads::tests::a_synced_root_list_inspects_rows_until_the_limit_and_looks_ahead_one_id` |
| frameworks/discussion/DiscussionReadsTest.kt | detail retries a selected-read change once and never returns a partial window | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | detail refuses a second selected-read change | deferred | `DiscussionWorld`, T2. Related, not a port (a listing that changes on every read): `discussion_reads::tests::a_detail_whose_listing_changes_on_every_read_fails_after_two_attempts` |
| frameworks/discussion/DiscussionReadsTest.kt | detail retries a changed membership snapshot | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | an unselected recognized symlink is visible to detail | deferred | `DiscussionWorld` and a real symlink, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | indexed detail trusts prior unselected validity until reparse but detects selected corruption | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | synced detail updated time includes fresh selected comment timestamps | deferred | `DiscussionWorld`, T2. Related, not a port: the `updated` assertions of `discussion_reads::tests::a_detail_window_returns_the_limit_and_the_next_cursor_from_the_selected_read_and_the_stream` |
| frameworks/discussion/DiscussionReadsTest.kt | streamed fallback scans directory names twice while validating 1000 bodies | deferred | `DiscussionWorld` with its `onEntryNameScanned` hook, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | streamed detail prefers a malformed comment over a marker identity mismatch | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionReadsTest.kt | streamed detail prefers a later decode failure over an earlier comment mismatch | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted full reads stop detail and nested root listing without a failed summary | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted narrowed reads stop facts and the marker inside a page visit | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted JDBC reader acquisition stops indexed queries before file fallback | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionReadPermitLifetimeTest.kt | a detail read waits while the reparser holds raw entries through its final stamp | deferred | `DiscussionWorld` (T2). Round 7 has since ported `DiscussionReparser`, so it no longer blocks this row (Round 7 discussion internals). |
| frameworks/discussion/DiscussionReadPermitLifetimeTest.kt | a ninth narrowed facts read waits until a raw marker is consumed | deferred | `DiscussionWorld`, T2 |
| frameworks/discussion/DiscussionHeapProbeTest.kt | maximum-size indexed detail retains one selected comment | deferred | `DiscussionWorld` (T2) and a JVM heap probe |
| frameworks/discussion/DiscussionHeapProbeTest.kt | local profile heap probe | deferred | `DiscussionWorld` (T2) and a JVM heap probe |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | twenty rounds of create comment and resolve stay fresh | deferred | the discussion watcher (`plainbase-fs`) and `DiscussionWorld` (T2) |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a malformed file becomes unreadable | deferred | the discussion watcher (`plainbase-fs`) and `DiscussionWorld` (T2) |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | incomplete is listed on the root and never on the page | deferred | the discussion watcher (`plainbase-fs`) and `DiscussionWorld` (T2). Fake half of the list assertions: `discussion_reads::tests::a_marker_without_a_page_and_an_incomplete_discussion_are_listed_on_the_root_and_never_on_the_page` |
| frameworks/discussion/DiscussionBootTest.kt | a symlinked collection is unsynced across delete and restart | deferred | `DiscussionDb` and the restore and reconcile helpers in `DiscussionBoot` (`plainbase-store`) are ported. The test still needs `DiscussionBoot.run` orchestration and `BootWorld` (T2) and is assigned to `boot-run`. The `DiscussionReadFailed` from a symlinked visit is in `discussion_reads::tests::a_failed_symlinked_or_lost_visit_is_never_served`. |
| frameworks/discussion/DiscussionBootTest.kt | an unreadable discussion at boot is failed and the root is synced | deferred | `DiscussionBoot` (`plainbase-store`), `BootWorld` (T2) |
| frameworks/discussion/DiscussionBootTest.kt | an unavailable root at boot is unsynced and never an empty listing | deferred | `DiscussionBoot` (`plainbase-store`), `BootWorld` (T2) |
| frameworks/discussion/DiscussionBootTest.kt | a root found corpus missing after boot never serves an empty listing | deferred | `DiscussionBoot` (`plainbase-store`), `BootWorld` (T2) |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | one unreadable discussion is isolated as failed | deferred | `DiscussionWorld` (T2). Round 7 has since ported `DiscussionReparser`, so it no longer blocks this row (Round 7 discussion internals). |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | strict recovery re-reads every id and never trusts stamps | deferred | `DiscussionWorld` (T2) |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed row heals on the next tick | deferred | `DiscussionWorld` (T2) |
| frameworks/discussion/DiscussionWireGoldenTest.kt | actual failed reparse and degraded file failure expose one stable wire reason | deferred | `DiscussionWorld` (T2); the projection is `discussion_read_projection.rs`. The failed summary's reason is in `discussion_reads::tests::a_failed_full_read_is_a_failed_summary_and_a_lost_root_fails_the_list`. Round 7 has since ported `DiscussionReparser`, so it no longer blocks this row (Round 7 discussion internals). |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | a synced malformed marker yields an audited unreadable refusal | deferred | the 409 `discussion_unreadable` is the facade's mapping (GuardedDiscussionFacade.kt:323) of a real `DiscussionReads.claim` answering `Known("unreadable")` from a synced row. Needs `GuardedDiscussionFacade` and `DiscussionWorld` (T2). No fake half for an `unreadable` row; the synced arm passes the row's state through (`discussion_reads::tests::a_synced_claim_answers_from_the_row_and_its_comment_entry`) |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | an unsynced malformed or oversized comment can be purged through the real store | deferred | the 409 `discussion_unreadable` comes from a real unsynced `DiscussionReads.claim` answering `Known("unreadable")` for a bad comment. Needs `GuardedDiscussionFacade`, `LocalDiscussionStore` (`plainbase-fs`) and `DiscussionWorld` (T2). Related, not a port (an unreadable marker): `discussion_reads::tests::a_files_claim_keeps_known_degraded_states_and_reserves_unknown_for_failed_and_symlinked_reads` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | synced failed row and unsynced marker I O failure return 503 | deferred | both 503 `content_unreadable` answers are the facade's mapping (GuardedDiscussionFacade.kt:297, :321) of a real `DiscussionReads` answering `Present(Unknown)` for a synced `failed` row and `Unknown` for the unsynced `fallbackReads` (:389) whose marker read fails. Needs `GuardedDiscussionFacade`, `LocalDiscussionStore` (`plainbase-fs`) and `DiscussionWorld` (T2). Fake halves of the two claims: `discussion_reads::tests::a_synced_claim_answers_from_the_row_and_its_comment_entry`, and for a marker read that errs or fails `discussion_reads::tests::a_files_claim_answers_unknown_for_a_lost_root_and_a_store_error` and `discussion_reads::tests::a_files_claim_keeps_known_degraded_states_and_reserves_unknown_for_failed_and_symlinked_reads` |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` names `DiscussionReads.kt` (:4416). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` names DiscussionReads.kt's declarations, `failedSummary` included (:4469, :4520-4526). Checks the Kotlin source tree, not behavior |

Left out, read and judged to use these types only as fixtures for another subject: `DiscussionFacts` values handed to
`PolicyService.checkDiscussion` in `DiscussionPolicyTest.kt` and to `DiscussionWriter` in `DiscussionWriterTest.kt:322`;
the mocked `DiscussionReads` in the other `GuardedDiscussionFacadeTest.kt` tests, whose subject is the facade; the spies in `DiscussionRoutesTest.kt:96`, `:208-211` and `DiscussionConfigWiringTest.kt:55`, `:77-80`, `:166`,
which assert the gate made no call; the other `DiscussionWireGoldenTest.kt` tests, whose subject is
`DiscussionReadProjection`'s wire DTO; the remaining tests of `DiscussionBootTest.kt`, `DiscussionWatchFreshnessTest.kt`
and `DiscussionReparseInterleavingTest.kt`, which never call `DiscussionReads`; and the harnesses `DiscussionWorld.kt`
and `McpDiscussionFixture.kt`.

Rust-only tests in this section (fake halves above, plus these, which have no Kotlin counterpart). Each D3 site and `Err`
path has one: the synced claim try (:91-104), the files claim try (:107-147), the page rows try (:161-171), detail's try
(:200-213) with the :371 check, the detail row try (:219-227), `queryRows` (:501-515), the marker read in the visit
(:386-395), `fullSummary` (:517-534) and `visit` (:537-548). Seen red under a mutation: the visitor carry-forward (three
tests red when the kept failure was dropped), the hazard 2 order (three red when `ById` was reversed), and the :371 check
(one red when it returned a store failure):

- `discussion_reads::tests::a_synced_claim_answers_from_the_row_and_its_comment_entry`
- `discussion_reads::tests::a_files_claim_answers_unknown_for_a_lost_root_and_a_store_error`: the wildcard at :140-146
- `discussion_reads::tests::a_synced_page_list_answers_from_the_rows_without_the_files`
- `discussion_reads::tests::the_file_lists_keep_the_smallest_ids_in_text_order_whatever_the_visit_order`: hazard 2
- `discussion_reads::tests::a_visitor_failure_stops_the_walk_and_wins_over_the_store_answer`: the visitor arm of
  :545-547
- `discussion_reads::tests::a_failed_lookahead_falls_back_to_the_files_after_inspected_rows`: `queryRows` at :493
- `discussion_reads::tests::a_synced_root_list_inspects_rows_until_the_limit_and_looks_ahead_one_id`
- `discussion_reads::tests::an_unreadable_or_failed_row_projects_detail_without_reading_the_files`
- `discussion_reads::tests::a_failed_detail_row_read_enters_unsynced_with_its_text_and_reads_the_files`: :219-227
- `discussion_reads::tests::the_present_discussion_check_is_an_err_that_detail_answers_as_a_read_failure`: :371
- `discussion_reads::tests::a_store_failure_lifts_unavailable_and_keeps_io_and_other_as_store`: D3 rule 4
- `discussion_reads::tests::root_unavailable_lifts_to_unavailable`: D3 rule 4
- `discussion_reads::tests::a_discussion_read_failure_lifts_to_failed`: D3 rule 4
- `discussion_reads::tests::a_read_failure_converts_to_its_service_error_variant`: D3 rule 4
- `discussion_reads::tests::rethrow_lifted_keeps_the_lifted_failures_and_wraps_the_rest_with_their_text`
- `discussion_reads::tests::a_page_limit_above_page_limit_panics_with_the_kotlin_require_message`
- `discussion_reads::tests::a_root_limit_of_zero_panics_with_the_kotlin_require_message`
- `discussion_reads::tests::a_detail_limit_above_detail_limit_panics_with_the_kotlin_require_message`
- `discussion_reads::tests::a_root_outside_the_scope_panics_with_the_kotlin_message`

## Round 6 U5

Files: `service/proposal_service.rs` (all of ProposalService.kt; `synthetic_email` arrived with U1b) and
`service/page_root_resolver.rs` (PageRootResolver.kt). Found by `rg` over both test trees for `ProposalService`,
`PageRootResolver`, `ResolvedClaimants`, `RootStatus`, `proposalEligible`, `reconcileApplying`, `ProposalContentWriter` and
the outcome types, then each use read. Row rule: a test has a row when its subject is the proposal lifecycle or the root
resolution, through the service or through a route. Test names were read from each file's `test("...")` declarations; an
em dash in one is written as a colon after a golden file name and as a hyphen elsewhere. Older rows elsewhere in this
ledger and in `model.md` that named `ProposalService` or `PageRootResolver` as their blocker were re-pointed in this unit.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/ProposalServiceTest.kt | proposeEdit resolves target_path from page_id and stores a PENDING row with a computed diff | service/proposal_service::propose_edit_resolves_target_path_from_page_id_and_stores_a_pending_row_with_a_computed_diff | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | an edit base_hash mismatch is stale_base and persists nothing (hole #2 mismatch branch) | service/proposal_service::an_edit_base_hash_mismatch_is_stale_base_and_persists_nothing_hole_2_mismatch_branch | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | an edit whose page_id resolves to no published page is stale_base, nothing inserted (target-missing branch) | service/proposal_service::an_edit_whose_page_id_resolves_to_no_published_page_is_stale_base_nothing_inserted_target_missing_branch | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | an edit whose currentBytes is null (target deleted) is stale_base, nothing inserted | service/proposal_service::an_edit_whose_current_bytes_is_null_target_deleted_is_stale_base_nothing_inserted | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | a client target_path disagreeing with the resolved path is InvalidRequest (C3) | service/proposal_service::a_client_target_path_disagreeing_with_the_resolved_path_is_invalid_request_c3 | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | proposeCreate stores the passed page_id + the given blob on the row over an empty base (a pure store - no mint/patch) | service/proposal_service::propose_create_stores_the_passed_page_id_the_given_blob_on_the_row_over_an_empty_base_a_pure_store_no_mint_patch | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | the stored diff survives the live page converging on the proposed content (§0.13(i) freeze) | service/proposal_service::the_stored_diff_survives_the_live_page_converging_on_the_proposed_content_0_13_i_freeze | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | base_drifted: a create flips to true when a content file occupies the target (hole #1) | service/proposal_service::base_drifted_a_create_flips_to_true_when_a_content_file_occupies_the_target_hole_1 | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | base_drifted: an edit is true when the live hash no longer matches the stored base_hash | service/proposal_service::base_drifted_an_edit_is_true_when_the_live_hash_no_longer_matches_the_stored_base_hash | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | reject of a PENDING returns Rejected; a second reject is NotPending; an unknown id is NotFound | service/proposal_service::reject_of_a_pending_returns_rejected_a_second_reject_is_not_pending_an_unknown_id_is_not_found | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: Written -> Applied; the row is APPLIED with the commit | service/proposal_service::apply_written_applied_the_row_is_applied_with_the_commit | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: WrittenButUnindexed -> Applied + reindexDeferred; applied_commit null + status_reason reindex_deferred | service/proposal_service::apply_written_but_unindexed_applied_reindex_deferred_applied_commit_null_status_reason_reindex_deferred | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: Conflict (drift) -> Conflicted (rebasable) | service/proposal_service::apply_conflict_drift_conflicted_rebasable | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: idempotent-replay Conflict (currentHash == hash(proposed)) -> Applied, not Conflicted | service/proposal_service::apply_idempotent_replay_conflict_current_hash_hash_proposed_applied_not_conflicted | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: Unreadable -> Failed with the STABLE status_reason 'unreadable' (no raw cause) | service/proposal_service::apply_unreadable_failed_with_the_stable_status_reason_unreadable_no_raw_cause | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: UnsupportedEdit -> Failed | service/proposal_service::apply_unsupported_edit_failed | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply of a CREATE claims APPLYING + drives the writer; each create-reachable WriteOutcome maps to its terminal | service/proposal_service::apply_of_a_create_claims_applying_drives_the_writer_each_create_reachable_write_outcome_maps_to_its_terminal | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: a double-claim loser returns NotPending and the writer is NEVER invoked | service/proposal_service::apply_a_double_claim_loser_returns_not_pending_and_the_writer_is_never_invoked | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply of an unknown id -> NotFound; of a non-PENDING row -> NotPending | service/proposal_service::apply_of_an_unknown_id_not_found_of_a_non_pending_row_not_pending | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | apply: a thrown write (bytes did NOT land) rethrows AND un-wedges the row to PENDING (decidable again) | service/proposal_service::apply_a_thrown_write_bytes_did_not_land_rethrows_and_un_wedges_the_row_to_pending_decidable_again | ported; Kotlin's writer throws `error("boom: ...")`, this writer returns `Err(ServiceError::Internal)` with the same text, since the facade binding's failures are `ServiceError`s. The panic form is the Rust-only `a_panic_inside_the_apply_before_the_bytes_land_returns_the_applying_row_to_pending_and_resumes_the_panic` |
| domain/service/ProposalServiceTest.kt | apply: a thrown write AFTER the bytes landed rethrows AND stamps APPLIED (recovered), not stuck APPLYING | service/proposal_service::apply_a_thrown_write_after_the_bytes_landed_rethrows_and_stamps_applied_recovered_not_stuck_applying | ported; the writer returns `Err` where Kotlin's throws (as above). The panic form is the Rust-only `a_panic_inside_the_apply_after_the_bytes_landed_stamps_the_row_applied_recovered_and_resumes_the_panic` |
| domain/service/ProposalServiceTest.kt | rebase of a CONFLICTED edit re-pins base+diff over the intervening bytes; proposed_content unchanged; status PENDING | service/proposal_service::rebase_of_a_conflicted_edit_re_pins_base_diff_over_the_intervening_bytes_proposed_content_unchanged_status_pending | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | rebase of a non-CONFLICTED row -> NotConflicted | service/proposal_service::rebase_of_a_non_conflicted_row_not_conflicted | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | rebase against an UNVERIFIED absence throws 503 - it does NOT stamp the row terminally rebase_target_gone | service/proposal_service::rebase_against_an_unverified_absence_throws_503_it_does_not_stamp_the_row_terminally_rebase_target_gone | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | proposeEdit against an UNVERIFIED absence throws 503 - never StaleBase ('your base moved' is a lie here) | service/proposal_service::propose_edit_against_an_unverified_absence_throws_503_never_stale_base_your_base_moved_is_a_lie_here | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | the review QUEUE still renders over an unverified absence: base_drifted = true, and it does NOT throw | service/proposal_service::the_review_queue_still_renders_over_an_unverified_absence_base_drifted_true_and_it_does_not_throw | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | rebase whose pathOf returns null -> Gone AND the row is FAILED with status_reason rebase_target_gone | service/proposal_service::rebase_whose_path_of_returns_null_gone_and_the_row_is_failed_with_status_reason_rebase_target_gone | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | rebase Gone RACE: a lost failConflicted CAS (a concurrent transition won the row) returns NotConflicted, not Gone | service/proposal_service::rebase_gone_race_a_lost_fail_conflicted_cas_a_concurrent_transition_won_the_row_returns_not_conflicted_not_gone | ported; Kotlin's `object : ProposalRepository by backing` is `ScriptedRepo` with `Fault::LoseFailConflicted`, delegating every other method |
| domain/service/ProposalServiceTest.kt | reconcileApplying: disk == proposed at the current pageId path -> APPLIED with NULL approver + recovered + null commit | service/proposal_service::reconcile_applying_disk_proposed_at_the_current_page_id_path_applied_with_null_approver_recovered_null_commit | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | reconcileApplying: disk does NOT match (write did not land) -> PENDING; a non-APPLYING row is untouched | service/proposal_service::reconcile_applying_disk_does_not_match_write_did_not_land_pending_a_non_applying_row_is_untouched | ported, same inputs and expected values. The second assertion cannot fail on its own, in Kotlin as here: the fixture and the service each start a new id provider, so the APPLYING edit and the PENDING create both get `...0001`, and the first-match lookup reads the edit row again |
| domain/service/ProposalServiceTest.kt | reconcileApplying CREATE: disk at target_path == proposed -> APPLIED + recovered + NULL approver + null commit | service/proposal_service::reconcile_applying_create_disk_at_target_path_proposed_applied_recovered_null_approver_null_commit | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | reconcileApplying CREATE: no/mismatched disk file at target_path -> PENDING (re-drivable, never wedged) | service/proposal_service::reconcile_applying_create_no_mismatched_disk_file_at_target_path_pending_re_drivable_never_wedged | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | reconcileApplying moved-page: disk landed at the NEW pageId path -> APPLIED (not mis-reconciled to PENDING) | service/proposal_service::reconcile_applying_moved_page_disk_landed_at_the_new_page_id_path_applied_not_mis_reconciled_to_pending | ported, same inputs and expected values |
| domain/service/ProposalServiceTest.kt | reconcileApplying never rewrites a durable row when its root cannot supply trustworthy evidence | service/proposal_service::reconcile_applying_never_rewrites_a_durable_row_when_its_root_cannot_supply_trustworthy_evidence | ported, all four cases, each labelled with its Kotlin clue |
| domain/service/PageRootResolverResolveTest.kt | One always names a durable claimant: resolve(One).root in rootsHoldingId(id) | service/page_root_resolver::one_always_names_a_durable_claimant_resolve_one_root_in_roots_holding_id_id | ported over `AmbiguousIdMap`, a decorator over the in-test `MemIdMap` that models AmbiguousIdMap.kt:24-55 (live claims at `live/<id>.md`, materialized; `binding_in_root` as `singleOrNull`; one tombstone per retired root). The registry is built directly: the Kotlin temp directory is never read |
| domain/service/PageRootResolverResolveTest.kt | no claimant -> None | service/page_root_resolver::no_claimant_none | ported over `AmbiguousIdMap`, a decorator over the in-test `MemIdMap` that models AmbiguousIdMap.kt:24-55 (live claims at `live/<id>.md`, materialized; `binding_in_root` as `singleOrNull`; one tombstone per retired root). The registry is built directly: the Kotlin temp directory is never read |
| domain/service/PageRootResolverResolveTest.kt | COUNT is unconditional: two durable claimants -> Ambiguous, ranked in D7 order (never collapsed by a snapshot) | service/page_root_resolver::count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot | ported over `AmbiguousIdMap`, a decorator over the in-test `MemIdMap` that models AmbiguousIdMap.kt:24-55 (live claims at `live/<id>.md`, materialized; `binding_in_root` as `singleOrNull`; one tombstone per retired root). The registry is built directly: the Kotlin temp directory is never read |
| domain/service/PageRootResolverResolveTest.kt | an UNREGISTERED claimant is filtered out (detached root) | service/page_root_resolver::an_unregistered_claimant_is_filtered_out_detached_root | ported over `AmbiguousIdMap`, a decorator over the in-test `MemIdMap` that models AmbiguousIdMap.kt:24-55 (live claims at `live/<id>.md`, materialized; `binding_in_root` as `singleOrNull`; one tombstone per retired root). The registry is built directly: the Kotlin temp directory is never read |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a DETACHED pin is None even when it durably binds the id | service/page_root_resolver::resolve_pinned_a_detached_pin_is_none_even_when_it_durably_binds_the_id | ported over `AmbiguousIdMap`, a decorator over the in-test `MemIdMap` that models AmbiguousIdMap.kt:24-55 (live claims at `live/<id>.md`, materialized; `binding_in_root` as `singleOrNull`; one tombstone per retired root). The registry is built directly: the Kotlin temp directory is never read |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a REGISTERED pin that holds no live binding is None (fail-CLOSED, never a re-resolve) | service/page_root_resolver::resolve_pinned_a_registered_pin_that_holds_no_live_binding_is_none_fail_closed_never_a_re_resolve | ported over `AmbiguousIdMap`, a decorator over the in-test `MemIdMap` that models AmbiguousIdMap.kt:24-55 (live claims at `live/<id>.md`, materialized; `binding_in_root` as `singleOrNull`; one tombstone per retired root). The registry is built directly: the Kotlin temp directory is never read |
| domain/service/PageRootResolverResolveTest.kt | resolvePinned: a registered pin holding a LIVE binding is One(pin) | service/page_root_resolver::resolve_pinned_a_registered_pin_holding_a_live_binding_is_one_pin | ported over `AmbiguousIdMap`, a decorator over the in-test `MemIdMap` that models AmbiguousIdMap.kt:24-55 (live claims at `live/<id>.md`, materialized; `binding_in_root` as `singleOrNull`; one tombstone per retired root). The registry is built directly: the Kotlin temp directory is never read |
| frameworks/ktor/ProposalGoldenTest.kt | propose-edit-pending.json: a 201 ProposeChangeResponse (edit) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | propose-create-pending.json: a 201 ProposeChangeResponse (create) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | change-detail.json: a get_change ChangeDetail (all fields, decision fields null while pending) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | list-changes.json: a list_changes wrapper object {proposals:[…]} | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | reject-rejected.json: a 200 reject ChangeDetail (status REJECTED, decision fields populated) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | error-invalid-propose-request.json: the 400 invalid_propose_request envelope | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | error-stale-base.json: the 400 stale_base envelope | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | error-not-pending.json: the 409 not_pending envelope | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | error-not-found.json: the 404 not_found envelope (reuses ErrorCodes.NOT_FOUND) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | apply-applied.json: a 200 ApplyResultResponse (no warnings) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | apply-conflicted.json: a 409 ConflictedResponse (code=conflicted + current_hash) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | apply-not-pending.json: the 409 not_pending envelope (the double-approve loser / already-terminal) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | apply-failed.json: the 422 apply_failed envelope (STABLE 'unreadable' message, no raw cause) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | apply-not-found.json: the 404 not_found envelope (apply of an unknown id) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | invalid-create-content.json: the 400 invalid_create_content envelope (a create blob the patcher refused) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-pending.json: a 200 RebasedResponse (status=PENDING, re-pinned base + recomputed diff) | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-not-conflicted.json: the 409 not_conflicted envelope | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | rebase-gone.json: the 422 apply_failed envelope for a deleted rebase target | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | the status string set is the frozen append-only six | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalGoldenTest.kt | operation casing round-trips wire <-> domain <-> wire for BOTH edit and create | deferred | Needs the protocol DTOs and `RestJson` (`frameworks/protocol`, `frameworks/ktor/dto`: plainbase-protocol), not ported. It builds each DTO from literals plus `unified_diff` and `content_hash` and never calls `ProposalService`, so it lands with the protocol unit |
| frameworks/ktor/ProposalRouteTest.kt | the happy propose(edit)/list/get/reject round-trip | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported. The service half is `reject_of_a_pending_returns_rejected_a_second_reject_is_not_pending_an_unknown_id_is_not_found` |
| frameworks/ktor/ProposalRouteTest.kt | the happy propose(create) path stores a PENDING create proposal over an empty base | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalRouteTest.kt | proposal writes reject the wrong media type and malformed UTF-8 without persisting | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalRouteTest.kt | decision routes reject non-canonical proposal ids before invoking proposal state transitions | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalRouteTest.kt | reject requires JSON and rejects a malformed body | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalRouteTest.kt | decision routes expose the terminal-state matrix and cap reject bodies | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalRouteTest.kt | §0.13(i) freeze-proof: the stored diff survives the live page converging on the proposed content | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported. The service half is `the_stored_diff_survives_the_live_page_converging_on_the_proposed_content_0_13_i_freeze` |
| frameworks/ktor/ProposalRouteTest.kt | base_drifted (create, hole #1): false when the target is free, true once a file occupies it | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported. The service half is `base_drifted_a_create_flips_to_true_when_a_content_file_occupies_the_target_hole_1` |
| frameworks/ktor/ProposalRouteTest.kt | F4 matrix: every invalid combination maps to its pinned code/status and persists nothing | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalRouteTest.kt | stale_base both branches: a matching base_hash succeeds; an UNPROVEN deletion is 503, a PROVEN one is stale_base | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalRouteTest.kt | BOM/CRLF in the source survives verbatim through the proposed_content BLOB (diff well-formed over it) | deferred | The `restTest` fixture (`RestHarness`, T3) and proposal routes are still needed. The temp-tree helper (`with_temp_tree`), `IndexHarness` (T1) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | enforced: a PROPOSE agent is DENIED approve (403); the proposal stays PENDING | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | enforced: an EDITOR is DENIED approve (403) | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | enforced: an ADMIN is ALLOWED approve (200); the live page now equals proposed_content; APPLIED | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | enforced: a PROPOSE agent + an EDITOR are DENIED rebase (403); an ADMIN is ALLOWED rebase | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | double-approve race: exactly one wins (200 + single APPLIED + page written once); the loser is 409 not_pending | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | apply-time drift -> 409 conflicted (code=conflicted + current_hash); the proposal is CONFLICTED (rebasable) | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | idempotent-replay -> 200 applied: the disk already equals proposed_content (a one-byte diff would conflict) | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | IdMismatch edit-apply -> 422 apply_failed; the proposal is FAILED + status_reason 'unsupported_edit: id' | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | page_moved: the apply writes to the page's CURRENT pageId path, not the stale target_path | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | WrittenButUnindexed -> 200 applied + reindex_deferred; applied_commit null; dirty page heals at next reconcile | deferred | The route fixture (`testRouteContext`) and proposal routes (T3) are still needed. `IndexHarness` (T1), `LocalContentStore` (`plainbase-fs`) and `ProposalService` are ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | Unreadable -> Failed + status_reason 'unreadable', no FS leak (fake MutatingFacade at the facade boundary) | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | explicit typed create proposal gains only id and approval writes its stored bytes verbatim | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-apply: ADMIN approve of a create-proposal MATERIALIZES the page; APPLIED; live bytes == proposed (id baked) | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-apply two-ADMIN race: exactly one wins claimApplying (200 applied); the loser is 409 not_pending; the page is written ONCE | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-degrade: an out-of-glob COMMIT agent POST /pages is a 202 + proposal_id (NOT 403); a PENDING create-proposal exists | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-degrade: a READ_ONLY agent POST /pages is 403 (the degrade's inner checkCreate denies); NO proposal stored | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | approved OUT-of-glob create LANDS (the PROPOSAL_APPLY bypass); + an off-mode AGENT approver still lands (keys on WriteOrigin, not principal) | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | in-glob COMMIT agent create is git-attributed to the agent (author == committer == the agent identity) | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported. Also needs `GitExecutor` (plainbase-git) |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | create-apply git attribution: the commit author == the snapshotted proposer, committer == the approving ADMIN | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported. Also needs `GitExecutor` (plainbase-git) |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | terminal create FAILED surfaces create_path_taken on get_change (a second create over an occupied path) | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | explicit malformed create propose -> 400 invalid_create_content; a no-frontmatter blob is ACCEPTED; an agent-supplied id -> 400 | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | get_change exposes the durable status_reason (PENDING -> null; APPLIED -> null on a clean apply) | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | rebase -> re-approve applies against the new base (last-writer-wins) | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | rebase Gone -> 422 apply_failed; the proposal is FAILED + status_reason 'rebase_target_gone' | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | git-attribution: the apply commit author == the snapshotted proposer, committer == the approving ADMIN | deferred | Needs `testRouteContext` and the proposal routes (T3), `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs), none ported; `ProposalService` is ported. Also needs `GitExecutor` (plainbase-git) |
| frameworks/ktor/ProposalAuthzRouteTest.kt | enforced: a READ_ONLY agent is DENIED propose (403) | deferred | Needs `testRouteContext` (T3). Propose is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalAuthzRouteTest.kt | enforced: a DENIED propose does NO author resolution before the deny is audited+thrown (check-first) | deferred | The propose path this test builds is ported in `guarded_proposal_facade.rs`, and `IndexHarness` and `LocalContentStore` are ported. The census assigns `ProposalAuthzRouteTest.kt:86` to later-ProposalRoutes. Meanwhile, the Rust-only `guarded_proposal_facade::tests::authorization_precedes_author_lookup_and_proposal_disclosure` pins denial before author lookup with different inputs (an unprivileged builtin human and a failing user repository in Rust, a READ_ONLY agent and a counting token repository in Kotlin). `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalAuthzRouteTest.kt | enforced: a PROPOSE agent is ALLOWED propose; the stored author snapshot is the token's agentLabel (C4) | deferred | Needs `testRouteContext` (T3). Propose is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalAuthzRouteTest.kt | enforced: reject from a non-ADMIN (EDITOR) is DENIED; from an ADMIN is ALLOWED | deferred | Needs `testRouteContext` (T3). Propose and reject are ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalAuthzRouteTest.kt | OFF mode (E1): a no-credential Anonymous propose SUCCEEDS and stores the synthetic anonymous author snapshot | deferred | Needs `testRouteContext` (T3). Propose is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | hidden live and retired content stays an ordinary REST miss, including assets | deferred | Needs `testRouteContext` (T3) and the REST read routes. The read guard is ported in `guarded_read_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | hidden proposals disclose nothing and remain pending until the target is re-included | deferred | Needs `testRouteContext` (T3). The full guarded proposal facade is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | deleted eligible targets retain proposal decisions and terminal history | deferred | Needs `testRouteContext` (T3). The full guarded proposal facade is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | new proposals outside configured scope are rejected without persistence | deferred | Needs `testRouteContext` (T3). Propose is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | standalone Mermaid files are refused by both proposal and direct create guards | deferred | Needs `testRouteContext` (T3). The guarded propose and create paths, `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | an edit proposal is hidden when its current durable binding moves outside scope | deferred | Needs `testRouteContext` (T3). The full guarded proposal facade is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | interrupted hidden edit and create stay APPLYING without reads and recover after reinclude | deferred | Needs `testRouteContext` (T3). Guarded proposal operations, including apply, are ported in `guarded_proposal_facade.rs`. Domain apply and recovery are ported in `proposal_service.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. The service half (an ineligible row stays APPLYING before any read) is the Rust-only `reconcile_applying_leaves_a_row_outside_the_content_scope_applying_and_passes_an_eligibility_failure_on` |
| frameworks/ktor/ProposalContentPolicyTest.kt | interrupted eligible deletion still returns to PENDING | deferred | Needs `testRouteContext` (T3). Guarded proposal operations, including apply, are ported in `guarded_proposal_facade.rs`. Domain apply and recovery are ported in `proposal_service.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/ProposalContentPolicyTest.kt | post-claim recovery leaves a moved-to-hidden edit APPLYING without reading content | deferred | Needs `testRouteContext` (T3). Guarded proposal operations, including apply, are ported in `guarded_proposal_facade.rs`. Domain apply and recovery are ported in `proposal_service.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. The same Rust-only test covers the eligibility gate inside `recover_applying_row`, which the apply recovery shares |
| frameworks/ktor/ProposalContentPolicyTest.kt | a missing root policy hides durable proposals without mutation until configuration returns | deferred | Needs `testRouteContext` (T3). The full guarded proposal facade is ported in `guarded_proposal_facade.rs`. `IndexHarness`, `LocalContentStore`, `ProposalService` and `PageRootResolver` are ported. |
| frameworks/ktor/EditProposalRootPinTest.kt | edit proposal root=docs (holds it) proceeds -> 201 Created | deferred | Needs `MultiRootRestHarness` (T3), not ported. The pin validation is `PageRootResolver::resolve_pinned`, ported with the resolver tests above |
| frameworks/ktor/EditProposalRootPinTest.kt | edit proposal root=notes (does NOT hold the id) -> StaleBase, durable-validated after checkEdit | deferred | Needs `MultiRootRestHarness` (T3), not ported. The pin validation is `PageRootResolver::resolve_pinned`, ported with the resolver tests above |
| frameworks/ktor/EditProposalRootPinTest.kt | omitting root resolves id_map-first and proceeds -> 201 | deferred | Needs `MultiRootRestHarness` (T3), not ported. The pin validation is `PageRootResolver::resolve_pinned`, ported with the resolver tests above |
| frameworks/ktor/EditProposalRootPinTest.kt | a FAKE-ambiguous id with NO root -> 409 ambiguous_page_id | deferred | Needs `MultiRootRestHarness` (T3), not ported. The pin validation is `PageRootResolver::resolve_pinned`, ported with the resolver tests above |
| frameworks/ktor/ProposalApplyRootPinTest.kt | an approved edit lands in the root it was filed against, even when another root now shares the page id | deferred | `ProposalService`, the guarded save path and guarded proposal apply are ported. Needs `guard-policy` coverage of guarded proposal apply over `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs) |
| frameworks/ktor/ProposalApplyRootPinTest.kt | the pin does not disturb a same-root apply: the edit still lands where it was approved | deferred | `ProposalService`, the guarded save path and guarded proposal apply are ported. Needs `guard-policy` coverage of guarded proposal apply over `IndexHarness` (T1) and `LocalContentStore` (plainbase-fs) |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | ${surface.label}: an ambiguous id -> 409 ambiguous_page_id naming THIS endpoint's retry urls | deferred | Needs the Ktor test application over `IndexHarness` (T1) and the REST, proposal and permalink routes (T3), none ported. The resolver answer it starts from is ported (`count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot`, `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none`) |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | the AGENT PUT of an ambiguous id -> 409 - a separate facade arm from the human PUT, so it is pinned separately | deferred | Needs the Ktor test application over `IndexHarness` (T1) and the REST, proposal and permalink routes (T3), none ported. The resolver answer it starts from is ported (`count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot`, `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none`) |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | POST /changes edit of an ambiguous id -> 409 naming the BODY field, with NO retry url | deferred | Needs the Ktor test application over `IndexHarness` (T1) and the REST, proposal and permalink routes (T3), none ported. The resolver answer it starts from is ported (`count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot`, `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none`) |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | bare permalink /p/{id} of an ambiguous LIVE id -> 300 + one Link per candidate (rank order) | deferred | Needs the Ktor test application over `IndexHarness` (T1) and the REST, proposal and permalink routes (T3), none ported. The resolver answer it starts from is ported (`count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot`, `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none`) |
| frameworks/ktor/AmbiguousPageIdWireTest.kt | bare permalink /p/{id} of an ambiguous RETIRED id -> 300 (the tombstone disambiguation) | deferred | Needs the Ktor test application over `IndexHarness` (T1) and the REST, proposal and permalink routes (T3), none ported. The resolver answer it starts from is ported (`count_is_unconditional_two_durable_claimants_ambiguous_ranked_in_d7_order_never_collapsed_by_a_snapshot`, `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none`) |
| frameworks/ktor/RootedMissHintTest.kt | a rooted miss returns one alternate link for its live holder | deferred | Needs the REST read route (T3) over `IndexHarness` (T1), not ported |
| frameworks/ktor/RootedMissHintTest.kt | a rooted miss returns rank-ordered alternate links for every live holder | deferred | Needs the REST read route (T3) over `IndexHarness` (T1), not ported |
| frameworks/ktor/RootedMissHintTest.kt | a hintless rooted miss has no Link header and remains uncacheable | deferred | Needs the REST read route (T3) over `IndexHarness` (T1), not ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 1 (a): BARE read is 503 - resolve id_map-first sees notes, the page is under main -> limbo | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 1 (b): PINNED read ?root=docs is 200 coherent-stale - snapshot HIT, no durable check | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 1 (c): PINNED write ?root=docs (non-owner) is 404 - durable-validate fails, blind One(main) would 200 | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 1 (c-agent): a COMMIT agent's PINNED write also durable-validates the owner | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 2 (d): PINNED write ?root=docs (durable owner, snapshot lags) is 503 absence_unverified | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 3 (e): a BARE write that LOSES the unbind race is 409 page_deleted, not 404 - both arms agree | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 3 (e-agent): a COMMIT agent's BARE write rechecks a live claimant that became a tombstone | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | fixture 4 (f): a ROOTED GET /p/docs/X that LOSES the unbind race is 410 Retired, never 404 | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | read ?root pins: main->200, notes(non-owner)->404, ghost->404, a/b(malformed)->400 | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/RootPinRestTest.kt | a REPEATED ?root is 400 invalid_root - the disambiguation surface never silently picks one of two pins | deferred | Needs `MultiRootRestHarness` (T3) over `IndexHarness` (T1), not ported; `PageRootResolver` is ported |
| frameworks/ktor/BareArmFailClosedTest.kt | R31: a SINGLE registered tombstone (no live) -> bare /p 410, bare REST read 404, bare propose StaleBase | deferred | Needs `MultiRootRestHarness` (T3), not ported. The resolver arms it reaches are ported: `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none` |
| frameworks/ktor/BareArmFailClosedTest.kt | R31: TWO registered tombstones (no live) -> bare /p 300 disambiguating WHICH tombstone, D7 rank order | deferred | Needs `MultiRootRestHarness` (T3), not ported. The resolver arms it reaches are ported: `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none` |
| frameworks/ktor/BareArmFailClosedTest.kt | R20/R21/R22/R22b: live in notes + a registered tombstone in main -> the fail-closed MIXED arms | deferred | Needs `MultiRootRestHarness` (T3), not ported. The resolver arms it reaches are ported: `a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | MASTER: a COMMIT agent's identical PUT is a 200 direct commit IN-glob and a 202 degrade OUT-of-glob | deferred | The degrade path is ported in `guarded_mutating_facade.rs` (plainbase-guard) and lands in `ProposalService`, which is ported. Needs the REST harness (T3) |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | agent-create: a PROPOSE agent POST /pages DEGRADES to a create-proposal (202); NO page created; an allowed CREATE@"proposal" audit | deferred | Needs the REST harness (T3). The guarded create downgrade and `ProposalService` are ported. |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | PUT-path stale_base 400: a COMMIT agent out-of-glob whose base_hash no longer matches disk → 400 stale_base; no proposal | deferred | The degrade path is ported in `guarded_mutating_facade.rs` (plainbase-guard) and lands in `ProposalService`, which is ported. Needs the REST harness (T3) |
| nativeTest/frameworks/sqldelight/DualRootIdentitySurvivalTest.kt | a cross-root duplicate id survives displacement and reclaim in-image | plainbase-store `sql_delight_id_map_repository::tests::a_cross_root_duplicate_id_survives_displacement_and_reclaim_in_image` | Ported in the store crate over the real identity map adapter and `PageRootResolver`; asserts `IdResolution::Ambiguous` with a retired candidate. See `ledger/store/sqldelight.md` |
| nativeTest/frameworks/cli/ForceRetireCommandNativeTest.kt | force-retire un-wedges the id - a fresh resolver over the same file reads it as gone | deferred | Needs the ForceRetire CLI command and invocation fixture. IdMapRepository is ported in plainbase-store (`ledger/store/sqldelight.md`); `PageRootResolver` is ported. Asserts `IdResolution.None` |
| frameworks/mcp/McpRootPinTest.kt | propose_change edit pin: root=docs (holds it) proceeds; root=ghost (non-owner) is stale_base, never a re-resolve | deferred | Needs `McpHarness` (a CIO server running `plainbaseModule` over `IndexHarness`, T1, and `testRouteContext`, T3), none ported. The MCP twin of the `EditProposalRootPinTest` rows; the pin validation is `PageRootResolver::resolve_pinned`, ported |
| frameworks/mcp/McpServerEnforcedTest.kt | PROPOSE agent: propose_change SUCCEEDS (a PENDING proposal) and the reads succeed too | deferred | Needs `McpHarness` (a CIO server running `plainbaseModule` over `IndexHarness`, T1, and `testRouteContext`, T3), none ported; `ProposalService` is ported. The MCP twin of the `ProposalAuthzRouteTest` allowed-propose row |
| frameworks/mcp/McpSurfaceTest.kt | proposed_content round-trips as UTF-8 bytes (no base64): multi-byte content stores verbatim | deferred | Needs `McpHarness` (a CIO server running `plainbaseModule` over `IndexHarness`, T1, and `testRouteContext`, T3), none ported; `ProposalService` is ported. Asserts the stored `proposed_content` bytes |
| frameworks/mcp/McpSurfaceTest.kt | propose_change maps malformed argument shapes and stale bases to stable client errors | deferred | Needs `McpHarness` (a CIO server running `plainbaseModule` over `IndexHarness`, T1, and `testRouteContext`, T3), none ported; `ProposalService` is ported. Its stale half is `ProposeOutcome::StaleBase` from a base-hash mismatch, the service half of `an_edit_base_hash_mismatch_is_stale_base_and_persists_nothing_hole_2_mismatch_branch` |

Rust-only tests (no Kotlin counterpart), each for the containment site, an `Err` path or a rule read from the Kotlin:

- `service/proposal_service::a_panic_inside_the_apply_before_the_bytes_land_returns_the_applying_row_to_pending_and_resumes_the_panic`: the
  containment site ProposalService.kt:213-262 under `catch_unwind`. Seen red (row left APPLYING) with the panic arm's
  recovery removed
- `service/proposal_service::a_panic_inside_the_apply_after_the_bytes_landed_stamps_the_row_applied_recovered_and_resumes_the_panic`: the landed
  twin. Seen red by the same edit
- `service/proposal_service::a_lost_terminal_stamp_is_an_internal_error_with_the_kotlin_message_and_the_row_is_recovered`: the `error()` at :253
  becomes an `Err` with its exact text, and the recovery still runs
- `service/proposal_service::a_failing_terminal_stamp_returns_the_store_error_and_the_row_is_recovered`
- `service/proposal_service::a_failing_recovery_replaces_the_apply_failure_and_leaves_the_row_applying`: Kotlin's recovery throw at :260 replaces
  the failure it was recovering from
- `service/proposal_service::propose_edit_against_a_downed_root_is_root_unavailable_and_persists_nothing` (:100)
- `service/proposal_service::rebase_against_a_downed_root_is_root_unavailable_and_leaves_the_row_conflicted` (:302)
- `service/proposal_service::reconcile_applying_leaves_a_row_outside_the_content_scope_applying_and_passes_an_eligibility_failure_on` (:395-401)
- `service/proposal_service::list_and_get_show_only_the_rows_the_eligibility_predicate_admits` (:460-474)
- `service/proposal_service::guard_of_carries_the_stored_row_facts` (:351)
- `service/page_root_resolver::claimants_rank_by_registry_order_not_by_name`: the rank comparator (:62) on a registry declared `zeta, docs, alpha`,
  where rank order and name order differ (the Kotlin Ambiguous test cannot tell them apart), and a duplicated claim
  collapsing to its first occurrence
- `service/page_root_resolver::a_live_claim_beside_a_registered_tombstone_is_ambiguous_and_a_purely_retired_id_is_none`: the MIXED arm, the
  de-duplicated `retired_roots`, the ranked tombstones and `ResolvedClaimants::retirement_at`
- `service/page_root_resolver::proposal_eligible_fails_closed_on_an_unknown_root_a_hidden_target_a_missing_page_id_and_a_hidden_claim`: every arm
  of :88-96, and the id map's failure as `Internal`
- `service/page_root_resolver::status_of_answers_detached_before_availability` (:127-131), and the `RootStatus` text the recovery log prints

Not ported from the fakes: `MemRepo.claimApplyingCalls` (ProposalServiceTest.kt:92) is counted and never read.

Left out (fixture use; not rows):

- Harnesses that build a resolver or a service for every test of another subject: `RestHarness`, `MultiRootRestHarness`,
  `AuthRouteHarness`, `McpHarness`, `McpDiscussionFixture`, `IndexHarness`, `ContentPolicyTestConstructors`,
  `nativeTest/frameworks/ktor/NativeRestWiring`; and single tests that do the same: `IndexBuilderCheckpointTest.kt:267`,
  `GuardedApplicationFactoryTest.kt:190`, `:213` (a relaxed mock service), `GuardedDiscussionFacadeTest.kt:515` (a mock
  resolver), `WriteAuthzOrderAndAuditOnceTest.kt` "a denied bare PUT of a FAKE-ambiguous id is 401, NEVER 409" (its subject
  is the auth gate's order; the resolver is fixture), `ServerRunTest.kt` "H2 real MCP proposal keeps the SSE GET and POST
  ordered through engine cancellation" (its subject is the engine's cancellation ordering; a fake facade returns the
  `ProposeOutcome`), `frameworks/mcp/McpErrorContainmentTest.kt` "list_changes recovers after one repository failure and
  checks revocation before repository access" (its subject is the MCP containment and the token check; the service only
  passes the repository's failure on) and `McpAvailabilityResultTest.kt` "propose_change maps a root outage inside the outer
  MCP error boundary" (the facade's availability gate answers before the service is called).
- Source and wiring inventories: `IndexCollaboratorAuthorityTest.kt` (:4421-4423, :4466-4468, :4583-4603, already recorded
  as the service declaration inventories), `GrantUnforgeabilityTest.kt:57` (not applicable under the grant mint, round 6
  U1a), `RuntimeCompositionArchitectureTest.kt:170`, `:180`, and `frameworks/koin/IndexModuleWiringTest.kt` (Koin is
  dropped).

## Round 6 U4

This unit adds `RebuildScheduler` and the `Alarm` port (`rebuild_scheduler.rs`) and `AnchorPrecompute` with
`PageReindexListener` (`anchor_precompute.rs`). Found by `rg` over both test trees for `RebuildScheduler`,
`AnchorPrecompute`, `PageReindexListener`, `DiscussionPublicationSignal`, `rootSynced`, `DEBOUNCE_MILLIS` and
`MAX_LATENCY_MILLIS`, then each hit read for whether an assertion is on this unit's output. The native tree has none.

`withPrecomputeWorld` (AnchorPrecomputeTest.kt:720-746) builds an IndexHarness over `LocalContentStore` (T1) and the
discussion adapters `LocalDiscussionStore`, `DiscussionDb` and `JdbcDiscussionRows` (T2), so every AnchorPrecomputeTest
row needs both; extra blockers are named per row. Where a Rust-only test runs the same flow over the in-crate fakes, the
row names it; those are extra tests with other inputs, not ports.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/RebuildSchedulerTest.kt | trailing debounce: nothing fires while events keep arriving; one rebuild fires when the tree goes quiet | `rebuild_scheduler::tests::trailing_debounce_nothing_fires_while_events_keep_arriving_one_rebuild_fires_when_the_tree_goes_quiet` | ported, same times and counts over the same fake clock |
| domain/service/RebuildSchedulerTest.kt | no events, no rebuilds - the scheduler is purely event-driven | `rebuild_scheduler::tests::no_events_no_rebuilds_the_scheduler_is_purely_event_driven` | ported. The Kotlin name has an em dash where this row has a hyphen |
| domain/service/RebuildSchedulerTest.kt | the 5s cap: a continuous event storm cannot starve the rebuild | `rebuild_scheduler::tests::the_5s_cap_a_continuous_event_storm_cannot_starve_the_rebuild` | ported, events every 100 ms through 9,900, fires at `[5000, 10000]` |
| domain/service/RebuildSchedulerTest.kt | single-flight dirty flag: N events during a running rebuild collapse into exactly ONE follow-up | `rebuild_scheduler::tests::single_flight_dirty_flag_n_events_during_a_running_rebuild_collapse_into_exactly_one_follow_up` | ported; the rebuild reaches the scheduler through a `OnceLock<Weak<..>>` (Kotlin's `lateinit var`) and calls `schedule` five times, which also shows a rebuild can re-enter `schedule` without deadlock |
| domain/service/RebuildSchedulerTest.kt | close() stops everything: pending work is dropped and later events are ignored | `rebuild_scheduler::tests::close_stops_everything_pending_work_is_dropped_and_later_events_are_ignored` | ported |
| domain/service/RebuildSchedulerTest.kt | a throwing rebuild is contained: the scheduler keeps serving the next event | `rebuild_scheduler::tests::a_throwing_rebuild_is_contained_the_scheduler_keeps_serving_the_next_event` | ported; Kotlin's `error(...)` is a panic here, the translation of a check |
| acceptance/Phase2AcceptanceTest.kt | criterion 15: the RebuildScheduler debounce/cap/single-flight is proven deterministically under a fake clock | not applicable | reruns RebuildSchedulerTest through `SelectedSuite` and requires at least 6 passing tests; the six are ported above and run under `cargo test` |
| acceptance/Phase2AcceptanceTest.kt | criterion 7: a file edited on disk outside Plainbase is searchable within 5 s (watcher, Linux only) | deferred | its 5 s budget runs through the scheduler's debounce. Needs `WatchingRestHarness` (T3), `FileWatcher` and `LocalContentStore` (plainbase-fs) and `ExecutorAlarm` (plainbase-lifecycle) |
| frameworks/filesystem/WatcherPipelineTest.kt | a 1,000-file burst converges with at most 3 rebuilds and a complete final snapshot | `plainbase-testkit/tests/watcher_pipeline.rs::a_1000_file_burst_converges_with_at_most_3_rebuilds_and_a_complete_final_snapshot` | The real watcher, ExecutorAlarm and IndexHarness publish all 1,000 pages in at most three scheduled rebuilds. The startup build is outside the burst count. |
| frameworks/filesystem/WatcherPipelineTest.kt | an external edit reaches the published page index - within 5s on Linux (criterion 7, page-index half) | `plainbase-testkit/tests/watcher_pipeline.rs::an_external_edit_reaches_the_published_page_index_within_5s_on_linux_criterion_7_page_index_half` | The real watcher registers before the initial rebuild and an external rewrite reaches the rooted index entry. Linux additionally requires convergence in under five seconds. |
| frameworks/lifecycle/Stage0cW1AlarmShutdownTest.kt | a real rebuild remains live through both alarm waits and retains DATA_DIR ownership | deferred | closes the scheduler, whose `close` must reach the alarm (RebuildScheduler.kt:58), and asserts the alarm's shutdown waits. Needs `ExecutorAlarm` and `CompletionWait` (plainbase-lifecycle) and the server-run ownership fixture. The delegation half is `rebuild_scheduler::tests::close_closes_the_alarm_after_the_scheduler_and_returns_its_failure` |
| domain/service/IndexBuilderReindexTargetedTest.kt | a page save precomputes that page with watcher events disabled | deferred | asserts the cached `pageHash` after the precompute runs. Needs the ReindexHarness adapters (`LocalContentStore`, `FlexmarkRenderer`, SQLDelight repositories, T1) and the discussion adapters (T2). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `ReindexHarness`, built directly over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1), and on the discussion adapters `DiscussionDb` and `LocalDiscussionStore` (T2). Round 7 has since ported `DiscussionPublicationSignal`, so it no longer blocks this row (Round 7 discussion internals). |
| frameworks/koin/DiscussionModuleTest.kt | the discussion listeners are one registered instance | deferred | asserts the publication listener and the `PageReindexListener` single are one instance. Needs the composition root (`plainbase-cli`). Round 7 has since ported `DiscussionPublicationSignal`, so it no longer blocks this row (Round 7 discussion internals). |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `AnchorPrecompute.kt` and `RebuildScheduler.kt` (:4411, :4423). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `PageReindexListener`, `AnchorPrecompute` and its companion (:4503-4504), and `RebuildScheduler`, `RebuildScheduler.Alarm` and its companion (:4608-4609). Checks the Kotlin source tree, not behavior |
| domain/service/AnchorPrecomputeTest.kt | cancelled marker permit clears running work without scheduling a retry | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/AnchorPrecomputeTest.kt | a precompute stores the hash of the marker it matched | deferred | Needs the precompute fixture (T1 and T2). The stored version, page hash and `Exact(9, 29)` match over fakes: `anchor_precompute::tests::a_precompute_stores_the_match_under_the_marker_version_and_the_page_hash`. Round 7 has since ported `AnchorMatches`, so it no longer blocks this row (Round 7 discussion internals). |
| domain/service/AnchorPrecomputeTest.kt | a superseded snapshot is pre-computed on the next signal | deferred | Needs the precompute fixture (T1 and T2). The re-queue of a changed page: `anchor_precompute::tests::a_changed_page_is_requeued_from_inside_the_run`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). Round 7 has since ported `DiscussionPublicationSignal`, so it no longer blocks this row (Round 7 discussion internals). |
| domain/service/AnchorPrecomputeTest.kt | a failed pre-compute page is retried with backoff | deferred | T1 and T2. The same flow over fakes (delays `[0, 1000]`, then the retry stores): `anchor_precompute::tests::a_failed_marker_read_is_retried_with_backoff_and_then_stores_the_match` |
| domain/service/AnchorPrecomputeTest.kt | absent incomplete and unreadable markers do not block later rows on the page | deferred | T1 and T2. Over fakes: `anchor_precompute::tests::skipped_markers_leave_the_later_rows_of_the_page_to_run` |
| domain/service/AnchorPrecomputeTest.kt | a discussions db match cache write unsyncs its root | deferred | T1 and T2. Over fakes: `anchor_precompute::tests::a_persistence_failure_writing_the_match_unsyncs_the_root` |
| domain/service/AnchorPrecomputeTest.kt | a failed retry alarm leaves the page eligible again | deferred | T1 and T2. The same flow over fakes: `anchor_precompute::tests::a_failed_retry_alarm_makes_the_page_ready_at_once` |
| domain/service/AnchorPrecomputeTest.kt | a root unavailable during pre-compute is not retried | deferred | T1 and T2. Over fakes: `anchor_precompute::tests::an_unavailable_root_is_marked_and_its_page_is_not_retried` |
| domain/service/AnchorPrecomputeTest.kt | a precompute stores matches with the blocking row writer | deferred | T1 and T2. The fakes' `try_write` is `unreachable!`, so every Rust-only test that stores a match also shows the blocking writer is used |
| domain/service/AnchorPrecomputeTest.kt | a page change precomputes every quote discussion on it | deferred | Needs the precompute fixture (T1 and T2). Round 7 has since ported `DiscussionPublicationSignal`, so it no longer blocks this row (Round 7 discussion internals). |
| domain/service/AnchorPrecomputeTest.kt | a publication revisits an unchanged page | deferred | Needs the precompute fixture (T1 and T2). Round 7 has since ported `DiscussionPublicationSignal`, so it no longer blocks this row (Round 7 discussion internals). |
| domain/service/AnchorPrecomputeTest.kt | a precompute drains reindexed pages before its publication full pass | deferred | T1 and T2. No Rust-only counterpart: the fakes hold one page |
| domain/service/AnchorPrecomputeTest.kt | a page reindexed during a full pass runs before the remaining full pass pages | deferred | T1 and T2. No Rust-only counterpart: the fakes hold one page |
| domain/service/AnchorPrecomputeTest.kt | a failing page backs off while other pages and the next full pass run immediately | deferred | T1 and T2. The growing backoff of one page: `anchor_precompute::tests::a_page_that_fails_again_backs_off_longer` |
| domain/service/AnchorPrecomputeTest.kt | a page deferred by an unsynced root is retried after recovery | deferred | T1 and T2. Over fakes: `anchor_precompute::tests::an_unsynced_root_defers_its_pages_until_root_synced` |
| domain/service/AnchorPrecomputeTest.kt | recovery uses the current page snapshot after an unsynced full pass | deferred | also needs `IndexBuilder.reindex` (U8). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/AnchorPrecomputeTest.kt | a full pass skips an unavailable scope root | deferred | T1 and T2. Over fakes: the second half of `anchor_precompute::tests::a_root_outside_the_scope_or_unavailable_is_never_precomputed` |
| domain/service/AnchorPrecomputeTest.kt | the precompute never skips a large page | deferred | T1 and T2 (a 1.1 MB page written to a real tree) |
| domain/service/AnchorPrecomputeTest.kt | the precompute only touches discussions attached to the page | deferred | T1 and T2. The attachment rule is `PageAttachment`'s, tested in `discussion/page_attachment.rs` |
| domain/service/AnchorPrecomputeTest.kt | publication and reindex exclude disabled scope even with seeded derived rows | deferred | T1 and T2. Over fakes: the first half of `anchor_precompute::tests::a_root_outside_the_scope_or_unavailable_is_never_precomputed` |

Left out, read and judged to use these types only as fixtures for another subject:

- `ServerRunOwnershipTest.kt` "a later watcher registration failure drains the earlier watcher and transferred alarm" and
  "HTTP construction refusal owns earlier watcher and scheduler services": the ownership fixture registers the alarm's own
  `close` (:308, :1011); the subject is the server run's cleanup.
- `Stage0cW1AlarmShutdownTest.kt` "a healthy actual owner return closes the graph without arming a held rebuild": the
  scheduler is built and never armed.
- `RebuildScheduler.Alarm` fakes handed to other subjects: `GitBundleDrActualCompletionTest.kt`, `GitBundleDrShipTest.kt`,
  `Stage0cW3DrShutdownTest.kt` (GitBundleDr), `DiscussionReparseInterleavingTest.kt` and `DiscussionWorld.kt`'s
  `ManualAlarm` (DiscussionReparseExecutor), `DiscussionWatchFreshnessTest.kt`.
- `DiscussionHeapProbeTest.kt` "local profile heap probe": environment-gated; builds and closes a precompute (:135, :250)
  and asserts nothing about its output.
- `PageReindexListener` as a recording fixture whose subject is the builder (U8): `IndexBuilderReindexTargetedTest.kt` "a
  failing search sync never loses the page precompute", `IndexModuleWiringTest.kt` "IndexModule passes page reindex
  listeners", `IndexRuntimeFactoryTest.kt` "observed and offline profiles forward real sources and keep authority boundaries
  distinct".
- `WritePathCorpusPerfTest.kt` "serve-shape create: ...": records the full-pass count and never fails on it (:228-236).
- The harnesses `WatchingRestHarness.kt` and `MultiRootRestHarness.kt`.

Rust-only tests in this unit (no Kotlin counterpart). Each D3 site has one; the ones marked "seen red" failed under the
named mutation and passed once it was restored:

- `rebuild_scheduler::tests::a_failing_rebuild_is_contained_and_the_scheduler_keeps_serving_the_next_event`: the `Err` a
  rebuild returns (RebuildScheduler.kt:84-95). Seen red, with the ported panic test, when the rebuild ran without
  `catch_unwind` and an `Err` skipped the reset
- `rebuild_scheduler::tests::close_closes_the_alarm_after_the_scheduler_and_returns_its_failure`: `Alarm::close` is reached
  (hazard 13) and its failure returned
- `rebuild_scheduler::tests::a_failed_alarm_is_returned_from_schedule_and_leaves_the_scheduler_armed`: Kotlin parity, `armed`
  stays set after a failed `after` (RebuildScheduler.kt:62-66)
- `rebuild_scheduler::tests::the_source_chain_names_every_cause_in_order`: the log text at both containment points (D3 rule 7)
- `rebuild_scheduler::tests::a_panic_message_keeps_a_str_or_string_payload`
- `rebuild_scheduler::tests::the_default_clock_reads_the_wall_clock_in_milliseconds`
- `anchor_precompute::tests::a_precompute_stores_the_match_under_the_marker_version_and_the_page_hash`
- `anchor_precompute::tests::a_persistence_failure_reading_the_match_cache_unsyncs_the_root_with_its_text`: the stored cause
  is `discussion persistence failed` at generation 1 (D3 rule 8)
- `anchor_precompute::tests::a_persistence_failure_writing_the_match_unsyncs_the_root`
- `anchor_precompute::tests::a_persistence_failure_reading_the_page_rows_unsyncs_the_root`: `RowReadError::Persistence`
- `anchor_precompute::tests::a_panicking_unsynced_callback_still_resets_running_and_then_leaves_the_run`: Kotlin's `finally`
  after a throwing catch arm (AnchorPrecompute.kt:160). Seen red (`running` stayed set) when the arms ran without
  `catch_unwind`
- `anchor_precompute::tests::an_undecodable_row_is_retried_with_backoff_and_the_root_stays_synced`: `RowReadError::Decode`
  goes to the retry. Seen red when it was routed to the persistence arm
- `anchor_precompute::tests::a_failed_marker_read_is_retried_with_backoff_and_then_stores_the_match` (AnchorPrecompute.kt:273)
- `anchor_precompute::tests::a_symlinked_marker_fails_the_page_into_a_retry` (:276)
- `anchor_precompute::tests::skipped_markers_leave_the_later_rows_of_the_page_to_run`
- `anchor_precompute::tests::an_unavailable_root_is_marked_and_its_page_is_not_retried` (:150-155)
- `anchor_precompute::tests::a_content_store_io_failure_is_retried`: `RootStoreError::Io` goes to the retry
- `anchor_precompute::tests::a_missing_content_store_is_retried`: the composition root's refusal of a root without a store
- `anchor_precompute::tests::a_panic_in_the_run_is_retried_and_later_work_still_arms`: the body's `catch_unwind`
  (:147-164). Seen red when the body ran without it
- `anchor_precompute::tests::a_failed_wake_alarm_lets_the_next_signal_arm_again` and
  `anchor_precompute::tests::a_panicking_wake_alarm_is_handled_like_a_failed_one`: the new D3 site at :110-119. Both seen red
  when the wake slot was not cleared
- `anchor_precompute::tests::a_failed_retry_alarm_makes_the_page_ready_at_once`: the new D3 site at :302-316. Seen red when
  the slot kept its alarm token instead of the ready one
- `anchor_precompute::tests::a_page_that_fails_again_backs_off_longer`
- `anchor_precompute::tests::a_changed_page_is_requeued_from_inside_the_run`: the `reindexed` call made from inside a run
  (:143) takes the lock again without deadlock
- `anchor_precompute::tests::an_unsynced_root_defers_its_pages_until_root_synced`
- `anchor_precompute::tests::a_root_outside_the_scope_or_unavailable_is_never_precomputed`
- `anchor_precompute::tests::close_drops_pending_work_and_closes_the_alarm` (hazard 13)
- `anchor_precompute::tests::the_retry_delay_doubles_from_one_second_to_a_five_minute_cap`
- `anchor_precompute::tests::each_failure_converts_to_the_arm_kotlin_catches_it_in`: one assertion per `From` (D3 rule 4).
  Seen red with the `Decode` mutation above

## Round 6 U3

This unit adds `RootLossClassifier` with `mark_if_gone` and `guarding` (`root_loss_classifier.rs`, next to the D3 types
unit's `RootLossCandidate`), `IndexSourceReader` (`index_source_reader.rs`), `IndexSnapshotAssembler`,
`RendererFactory` and `SnapshotAssemblyError` (`index_snapshot_assembler.rs`), and `IndexIdentityAssignments` and
`IdentityAssignmentError` (`index_identity_assignments.rs`).

Found by `rg` over both test trees for `RootLossClassifier`, `markIfGone`, `guarding`, `IndexSourceReader`,
`IndexSnapshotAssembler`, `IndexIdentityAssignments`, `resolveIdentities` and `requireDistinctIds`, then for the
reader's and the classifier's log and check texts ("vanished mid-scan", "scan FAILED", "skipping its scan", "is no
longer available", "between the walk and the read", "REFUSED it") and for `isAvailable(...) shouldBe false` after a
rebuild, plus every mark assertion `root.md`'s availability survey lists as made by the rebuild probe,
`RootLossClassifier` or the git exit boundary (MultiRootRuntimeTest, RootDeleteAuthorityTest, IndexBuilderMultiRootTest,
WritePipelineTest, ObservationEpochConvergenceTest, IndexBuilderFixtureTest, ServerRunTest, DiscussionReparseInterleavingTest);
each hit was read for whether its assertion is on this unit's output.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/IndexIdentityAssignmentsTest.kt | registered but unscanned root keeps its incumbent and reassigns a competing claim | deferred | drives `builder.rebuild()` with a partial-scan store decorator. Needs `IndexBuilder` (U8) and its graph's real adapters: `LocalContentStore`, `FrontmatterReader`, `FlexmarkRenderer` and the SQLDelight id map, checkpoint and alias repositories (T1). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexIdentityAssignmentsTest.kt | pre-pass id-map loser keeps its duplicate issue while binds replay in order | deferred | same blockers; also asserts the builder's alias `RedirectConflict` after the duplicate |
| domain/service/IndexIdentityAssignmentsTest.kt | later bind refusal leaves earlier durable effects and the old publication holder | deferred | same blockers, plus the publication holder and checkpoint listener. The refusal message it asserts (:178, `refusalMessage` at :478-480) is pinned by `index_identity_assignments::tests::a_refused_bind_is_the_check_message_and_leaves_the_earlier_binds` |
| domain/service/IndexIdentityAssignmentsTest.kt | eligible CREATE confirmation refusal preserves ordered fallback and old publication | deferred | drives `builder.rebuildAfterCreate(target)`. Needs `IndexBuilder` (U8) and the T1 graph. The confirmation-call contents and the fallback to ordered binds are pinned by `index_identity_assignments::tests::the_unchanged_confirmation_is_asked_only_for_an_allowed_clean_frontmatter_plan`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexIdentityAssignmentsTest.kt | mixed scan identity and alias issues retain their exact persisted order | deferred | same blockers; its first issue is the reader's `PathSlugCollision` from a real rebuild, and it reads the builder's warning through a logback appender |
| domain/service/IndexIdentityAssignmentsTest.kt | direct helper: identity issues are persisted before immediate ordered append | `index_identity_assignments::tests::direct_helper_identity_issues_are_persisted_before_immediate_ordered_append` | ported, same scans, witnesses, roots and seeded scan issue. The Kotlin graph builds a `LocalContentStore` it never reads, so the SQLDelight id map is the only adapter; here it is `MemIdMap` behind a recording decorator (tombstones answered from a script, issues kept). Kotlin's accumulator is a list that logs its own appends (`record-start`, `record-complete`, `append` events); a `Vec` cannot, so the events are one `record:` per issue write, persist-before-append is pinned by `a_failed_issue_write_stops_the_pass_before_the_issue_is_appended`, and append-before-next-bind (`append:` for the first duplicate before `bound:copy-b.md`, :425-435) by `a_refused_bind_after_a_recorded_issue_leaves_that_issue_appended` |
| domain/service/IndexSnapshotAssemblerTest.kt | should preserve an unread incumbent and publish a fresh peer on a complete walk | deferred | Needs `IndexBuilder` (U8) and IndexHarness (T1: `LocalContentStore`, `FlexmarkRenderer`). The assembler half (scanned sections replace, payload and hash from the read bytes) is pinned by the Rust-only tests below. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexSnapshotAssemblerTest.kt | should publish fresh peer content while omitting an incumbent from an incomplete walk | deferred | same blockers |
| domain/service/IndexSnapshotAssemblerTest.kt | should carry every skipped root page instance while publishing the readable root | deferred | same blockers. The carry by instance is pinned by `index_snapshot_assembler::tests::a_skipped_root_carries_its_previous_section_and_a_scan_always_wins` (`Arc::ptr_eq`). Its renderer factory tells roots apart with `runCatching { view.pageUrl(...) }`; the Rust test tells them apart by the view's asset URL instead, because `page_url` panics on a non-page path |
| domain/service/IndexSnapshotAssemblerTest.kt | should render each root from its URL-complete view and copy the single render result | deferred | same blockers (FlexmarkRenderer for the HTML and link outcomes). The per-root view, one render per page and the copied render fields are pinned by `index_snapshot_assembler::tests::each_root_renders_from_its_own_url_complete_view_and_keeps_that_render`, over a renderer that borrows its view through the real `LinkResolver` |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard buffered issues on a live history failure and record them once on retry | deferred | Needs `IndexBuilder` (U8) and its buffering graph's real adapters: `LocalContentStore`, `FrontmatterReader`, `FlexmarkRenderer` and the SQLDelight repositories (T1). The reader's half (a live history command failure skips the root without marking it) is pinned by `index_source_reader::tests::read_reprobes_a_history_command_or_io_failure_and_marks_only_a_gone_root`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should record issues from a materialized incomplete scan | deferred | same blockers. The reader's half (an incomplete scan still materializes and returns its URL issues) is pinned by `index_source_reader::tests::read_materializes_pages_in_utf16_path_order_with_assets_commits_and_buffered_issues` |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard every source buffer when a later source aborts unexpectedly | deferred | same blockers. The reader's half (an unexpected store failure propagates unchanged and marks nothing) is pinned by `index_source_reader::tests::read_returns_every_other_failure_without_probing_again_or_marking` |
| domain/service/RequireDistinctIdsTest.kt | IndexBuilder: a plan with ONE id for TWO pages throws BEFORE anything is bound - the id_map is untouched | deferred | also a row under "PageIdentityService". Needs `IndexBuilder` (U8) and the T1 graph (`LocalContentStore`, `FrontmatterReader`, `FlexmarkRenderer`, SQLDelight). The refusal before any bind, with the same broken provider, is pinned by `index_identity_assignments::tests::a_plan_with_one_id_for_two_pages_is_refused_before_any_bind`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/RequireDistinctIdsTest.kt | AdoptionPass: the SAME plan throws on the arm that makes it durable - no bind, no file rewritten | deferred | also a row under "PageIdentityService". Its subject is `AdoptionPass`, which uses `RootLossClassifier` only as a fixture. Needs the real `LocalContentStore` and the SQLDelight id map (T1). Pinned over fakes by the Rust-only `adoption_pass::tests::adoption_pass_the_same_plan_throws_on_the_arm_that_makes_it_durable_no_bind_no_file_rewritten`; see `## Round 7 AdoptionPass` |
| domain/service/RequireDistinctIdsTest.kt | the CONTROL: the same corpus with a HONEST id provider binds both pages, distinctly | deferred | also a row under "PageIdentityService". Needs `IndexBuilder` (U8) and the T1 graph. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/RequireDistinctIdsTest.kt | R14: the SAME id in two DIFFERENT roots passes - a cross-root duplicate is legal per-root | `page_identity_service::tests::r14_the_same_id_in_two_different_roots_passes_a_cross_root_duplicate_is_legal_per_root` | ported earlier, under "PageIdentityService" |
| domain/service/RequireDistinctIdsTest.kt | R14: the SAME id twice in ONE root still throws, naming ONE id for SEVERAL pages | `page_identity_service::tests::r14_the_same_id_twice_in_one_root_still_throws_naming_one_id_for_several_pages` | ported earlier, under "PageIdentityService" |
| domain/service/IndexBuilderFixtureTest.kt | one pass: each file read once, frontmatter values parsed once, and each page rendered once | deferred | counts reads, parses and renders through `builder.rebuild()`. Needs `IndexBuilder` (U8) and IndexHarness (T1: `LocalContentStore` over `fixtures/demo-docs`, `FrontmatterReader`, `FlexmarkRenderer`). One read per page and none per asset is pinned by `read_materializes_pages_in_utf16_path_order_with_assets_commits_and_buffered_issues`; one render per page by `each_root_renders_from_its_own_url_complete_view_and_keeps_that_render`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | a page removed between the tree walk and its classified read is skipped without minting identity | deferred | Needs `IndexBuilder` (U8) and IndexHarness (T1). The reader's `ConfirmedAbsent` arm is pinned by `index_source_reader::tests::read_buffers_an_unread_bound_page_and_drops_a_confirmed_absent_one`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | a root that disappears during page reads carries its last-good section and becomes unavailable | deferred | Needs `IndexBuilder` (U8) and IndexHarness (T1). The reader's half (IndexSourceReader.kt:115 then :53-59) is pinned by `index_source_reader::tests::read_marks_and_skips_a_root_whose_page_read_is_root_down`; the carry by `a_skipped_root_carries_its_previous_section_and_a_scan_always_wins`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/RootDeleteAuthorityTest.kt | a scan that vanishes MID-WALK and returns SHORT gets NO delete authority: the section carries, the checkpoints stay | deferred | also a row in `repository.md`. Needs `IndexBuilder` (U8) and its `AuthorityWorld` (T1). The exit probe that discards the short scan (IndexSourceReader.kt:46) is pinned by `index_source_reader::tests::read_discards_a_finished_scan_when_the_exit_probe_finds_the_root_gone`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | D-C4-10: an UNAVAILABLE root's page is carried WITH its id even when a scanned root now holds the same id | deferred | asserts the entry probe's mark (`isAvailable(EXTRA) shouldBe false`, :322) and the carried page. Needs `IndexBuilder` (U8) and its `World` (T1: `LocalContentStore`, `FrontmatterReader`, `FlexmarkRenderer`, SQLDelight). Pinned in part by `read_marks_and_skips_a_root_gone_at_the_entry_probe`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | R17: a carried down-root page whose bare id a scanned root now holds SURVIVES the snapshot (nothing filters a carry) | deferred | same blockers. That nothing filters a carried section is pinned in part by `a_skipped_root_carries_its_previous_section_and_a_scan_always_wins` |
| frameworks/ktor/HistoryRoutesTest.kt | GET /diff 404s for an unknown sha (NOT_FOUND, never a 500) | deferred | asserts, end to end, that `guarding` returns a live root's history failure unchanged so the route can find the unknown-revision source (D3 section 3). Needs `plainbase-http`, `GuardedReadFacade`, the git adapter and RestHarness (T3) |
| frameworks/ktor/HistoryRoutesTest.kt | GET /diff surfaces an operational failure as 500, not 404 | deferred | same blockers; `guarding`'s live-root arm is pinned by `root_loss_classifier::tests::guarding_reprobes_a_history_command_failure_and_lifts_into_service_error` |
| domain/service/IndexCollaboratorAuthorityTest.kt | reader direct surface | not applicable | also a row under "SectionSplitter and SearchIndexer": JVM reflection and a source fence over `IndexSourceReader`'s fields and constructor, not behavior. That the reader stays a concrete type is a signature fact here (`IndexSourceReader` is a struct; nothing takes a trait object for it) |
| domain/service/IndexCollaboratorAuthorityTest.kt | identity helper direct surface | not applicable | also a row under "SectionSplitter and SearchIndexer" and in `model.md`: JVM reflection over `IndexIdentityAssignments`' fields and constructor, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | snapshot assembler direct surface | not applicable | also a row under "SectionSplitter and SearchIndexer" and in `model.md`: JVM reflection and a source-token inventory of `IndexSnapshotAssembler`, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | assembler materialized result graph | not applicable | also a row under "SectionSplitter and SearchIndexer": a reflection fence over the types the assembler's result reaches, not behavior |
| domain/service/RootDeleteAuthorityTest.kt | a LIVE root whose scan FAILS fails that root's pass, not the rebuild - the other roots still index | deferred | its store's scan throws an IOException on a live root. Needs `IndexBuilder` (U8) and its `AuthorityWorld` (T1). The reader's half (re-probed, live, skipped unmarked, other sources unaffected) is pinned by `index_source_reader::tests::read_reprobes_a_store_io_failure_and_marks_only_a_gone_root`, whose second store fails the walk the same way. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). |
| frameworks/ktor/MultiRootRuntimeTest.kt | an extra root vanishing mid-run is marked, its section is CARRIED, and no durable row is deleted for it | deferred | asserts the rebuild probe's mark (:137) and the carried section. Needs the multi-root REST harness (T3) over the real store, builder and search |
| frameworks/ktor/MultiRootRuntimeTest.kt | a root that vanishes DURING history() is 503 root_unavailable and gets MARKED - never a 500 off a raw git failure | deferred | `guarding` behind `GuardedReadFacade.history` marks the root and answers 503 (:189). Needs `GuardedReadFacade`, the git adapter and the multi-root REST harness (T3). `guarding`'s gone arm is pinned by `guarding_reprobes_a_history_command_failure_and_lifts_into_service_error` |
| frameworks/ktor/MultiRootRuntimeTest.kt | a root that vanishes DURING diff() takes the same exit boundary as history() | deferred | same blockers (:205) |
| frameworks/ktor/MultiRootRuntimeTest.kt | a genuine git failure on a LIVE root still surfaces as itself - a real fault is never laundered into 'root down' | deferred | `guarding`'s live arm leaves the root unmarked (:222). Same blockers; pinned by the same Rust test's live case |
| frameworks/ktor/MultiRootRuntimeTest.kt | unavailability is STICKY: restoring the path does NOT bring the root back without a restart | deferred | after the probe marks the root, the reader skips it unprobed on the next pass (IndexSourceReader.kt:35-38). Needs the multi-root REST harness (T3). Pinned in part by `read_skips_a_root_already_marked_unavailable_without_probing_it` |
| frameworks/ktor/MultiRootRuntimeTest.kt | an UNMOUNTED root looks empty and is NOT: it is marked, carried, and nothing is deleted for it | deferred | the store's identity probe answers gone, so the reader's entry probe marks (:449). Needs `LocalContentStore` and the multi-root REST harness (T3). The reader's half is pinned by `read_marks_and_skips_a_root_gone_at_the_entry_probe` |

Left out, read and judged to need no row:

- Tests that build a `RootLossClassifier` as a fixture for another subject: `AdoptionPassTest.kt:726`,
  `ObjectContentStoreOracleTest.kt:312`, `RequireDistinctIdsTest.kt:167` (AdoptionPass) and `AbsenceClassifierTest.kt:119`
  (the reconcile test, whose subject is `WritePipeline`).
- `AdoptionPassTest.kt:566` asserts AdoptionPass's own "the bind REFUSED it" check, not this unit's.
- `EpochMintRestoreRaceTest.kt:37` and `IndexBuilderRescanTest.kt:189` name the reader or the refusal only in comments.
- `UnreadPageIsNotAbsentTest.kt` asserts limbo and retirement through `AbsenceWorld` (listed under "SectionSplitter and
  SearchIndexer"); the reader's unread buffering it relies on is pinned by
  `read_buffers_an_unread_bound_page_and_drops_a_confirmed_absent_one`.
- Tests that mark a root themselves and assert another component's reaction (the `markUnavailable` hits in
  `root.md`'s survey, `WritePipelineTest.kt:682` among them) do not run this unit's probe.
- Marks made by other components: `MultiRootRuntimeTest.kt` "an IDLE root that vanishes is marked..." (the watcher's
  liveness probe), "a CREATE into a vanished root is 503..." (the store's own mark-then-throw, LocalContentStore.kt:770),
  `DiscussionReparseInterleavingTest.kt:448` (the discussion store's mark), and the CORPUS_MISSING tripwire in
  `IndexBuilder` (`RootDeleteAuthorityTest.kt` "a root that scans to ZERO pages...", "a cross-root 'move' is
  UNDECIDABLE...", "a FRESH empty root trips nothing...").
- Availability checks that guard another subject: `MultiRootRuntimeTest.kt` :845 and :885 (preconditions for the
  proposal approve answers), :345 (watcher coverage), :403 (an epoch-proven drain); `ObservationEpochConvergenceTest.kt:136`
  (the store's rebind and the epoch); `ServerRunTest.kt` :2910 and :2922 (the boot identity rebind).

Rust-only tests in this unit (no Kotlin counterpart), each for an `Err` path, a D3 site or a rule read from the Kotlin
source:

- `root_loss_classifier::tests::mark_if_gone_marks_only_a_root_whose_probe_fails`
- `root_loss_classifier::tests::mark_if_gone_returns_the_probes_failure_and_marks_nothing`: RootLossClassifier.kt:45
- `root_loss_classifier::tests::guarding_turns_io_into_root_unavailable_only_when_the_store_reports_unavailable`: the
  test D3 section 3 names
- `root_loss_classifier::tests::guarding_reprobes_a_history_command_failure_and_lifts_into_service_error`
- `root_loss_classifier::tests::guarding_passes_a_non_candidate_through_without_probing`: :63-64 and the non-candidates
- `root_loss_classifier::tests::guarding_returns_the_probes_failure_in_place_of_the_calls`: :72
- `index_source_reader::tests::read_skips_a_root_already_marked_unavailable_without_probing_it`: :35-38
- `index_source_reader::tests::read_marks_and_skips_a_root_gone_at_the_entry_probe`: :40-41
- `index_source_reader::tests::read_materializes_pages_in_utf16_path_order_with_assets_commits_and_buffered_issues`:
  hazard 2 at :109 (seen red when the sort compared bytes), hazard 3 at :135, scan then URL issues
- `index_source_reader::tests::read_buffers_an_unread_bound_page_and_drops_a_confirmed_absent_one`: :116-131, hazard 3 at
  :106
- `index_source_reader::tests::read_marks_the_root_and_reason_a_classified_scan_failure_names`: :53-59
- `index_source_reader::tests::read_marks_and_skips_a_root_whose_page_read_is_root_down`: :115
- `index_source_reader::tests::read_discards_a_finished_scan_when_the_exit_probe_finds_the_root_gone`: :46-47
- `index_source_reader::tests::read_reprobes_a_store_io_failure_and_marks_only_a_gone_root`: :60, :69-76
- `index_source_reader::tests::read_reprobes_a_history_command_or_io_failure_and_marks_only_a_gone_root`: :60-61
- `index_source_reader::tests::read_returns_every_other_failure_without_probing_again_or_marking`: :62
- `index_source_reader::tests::read_returns_a_failing_probe_at_the_entry_the_exit_and_the_reprobe`: :40, :46, :72
- `index_source_reader::tests::the_source_chain_joins_every_cause`: the containment log renders the whole chain
- `index_snapshot_assembler::tests::each_root_renders_from_its_own_url_complete_view_and_keeps_that_render`: a renderer
  that borrows its view; lossy decode at :78
- `index_snapshot_assembler::tests::a_skipped_root_carries_its_previous_section_and_a_scan_always_wins`: :55-60
- `index_snapshot_assembler::tests::a_missing_identity_or_url_assignment_is_the_get_value_failure`: :30, :67
- `index_snapshot_assembler::tests::a_skeleton_the_page_index_refuses_is_returned_as_its_error`: :36
- `index_identity_assignments::tests::a_failed_issue_write_stops_the_pass_before_the_issue_is_appended`: :108-112
- `index_identity_assignments::tests::a_refused_bind_after_a_recorded_issue_leaves_that_issue_appended`: :102 and
  :108-112, the issue is appended before the next bind. Seen red when the appends were deferred until after the
  bind loop
- `index_identity_assignments::tests::a_refused_bind_is_the_check_message_and_leaves_the_earlier_binds`: the check at
  :95-101
- `index_identity_assignments::tests::a_plan_with_one_id_for_two_pages_is_refused_before_any_bind`: :75-76
- `index_identity_assignments::tests::the_unchanged_confirmation_is_asked_only_for_an_allowed_clean_frontmatter_plan`:
  :78-87
- `index_identity_assignments::tests::drafts_with_a_valid_frontmatter_id_resolve_and_bind_first_within_each_root`:
  hazard 2 at :49 (seen red when the boolean key was inverted)
- `index_identity_assignments::tests::the_owner_lookup_falls_through_a_disqualified_live_binding_to_the_tombstone`:
  :60-67
- `index_identity_assignments::tests::an_id_map_failure_while_resolving_is_the_stores_failure`: :57

## Round 6 U7

This unit adds the rest of `discussion_writer.rs` (`DiscussionCommand` and its seven command structs, `DiscussionWriteOutcome`,
`DiscussionWriterPorts`, `DiscussionWriter`) and `content_write_monitor.rs` (`ContentWriteMonitor`).

Found by `rg -l "DiscussionWriter|ContentWriteMonitor"` over both test trees, then by the writer's refusal codes
(`discussion_resolved`, `discussion_full`, `page_discussion_limit`, `discussion_too_large`, `comment_retracted`,
`already_resolved`, `already_open`, `reattach_page_level`, `stale_discussion`, `discussion_path_refused`,
`discussion_commit_uncertain`, `discussion_commit_failed`, `discussion_changed`, `page_changed`) and by
`DiscussionWriteOutcome`, each hit read for whether its assertion is on the writer's output.

Homes of the blockers: `WriterFixture` (DiscussionWriterTest.kt:1830-1899) builds a `LocalDiscussionStore`
(`frameworks/filesystem`, `plainbase-fs`, not ported) for every test; `DiscussionDb`, `JdbcDiscussionRows` (`plainbase-store`)
and the harness `DbFaults` are T2, as is `DiscussionWorld`; IndexHarness is T1; `GitCliHistoryProvider` and `GitExecutor` are
`plainbase-git`; the logback `ListAppender` log captures have no counterpart until the crate has a test subscriber (none in
its dependencies); nothing in the Rust server interrupts threads. "Fake half" names the Rust-only test below that makes the same assertions over
port fakes.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/DiscussionWriterTest.kt | start and comment mint comment ids from the provider | deferred | `LocalDiscussionStore` (T2). Fake half for the start: `a_start_commits_one_change_set_with_the_kotlin_message_identity_and_entry_paths` |
| domain/service/DiscussionWriterTest.kt | a comment on a missing discussion is not found | deferred | `LocalDiscussionStore` (T2). Fake half: `every_store_read_arm_maps_to_its_refusal` (`Absent`) |
| domain/service/DiscussionWriterTest.kt | a comment on an incomplete discussion is not found | deferred | writes the comment file directly, then reads through `LocalDiscussionStore` (T2). Fake half: `every_store_read_arm_maps_to_its_refusal` (a comment without a marker) |
| domain/service/DiscussionWriterTest.kt | a missing comment is not found | deferred | `LocalDiscussionStore` (T2). Fake half: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` |
| domain/service/DiscussionWriterTest.kt | a malformed marker refuses writes | deferred | `LocalDiscussionStore` (T2). Fake half: `every_store_read_arm_maps_to_its_refusal` (marker bytes `[1]`) |
| domain/service/DiscussionWriterTest.kt | page absence is classified | `discussion_writer::tests::page_absence_is_classified` | ported, same inputs and expected values. Kotlin's fixture builds the filesystem store, but none of the three arms reaches it; the fake store logs every call and the test asserts none was made |
| domain/service/DiscussionWriterTest.kt | a changed page is page changed | deferred | the reattach half installs through `LocalDiscussionStore` (T2). Fake half: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` (both halves) |
| domain/service/DiscussionWriterTest.kt | reattach reads the page the marker names | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | edit relies on the comment author rather than the actor or discussion starter | deferred | `LocalDiscussionStore` (T2). Fake half: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` (the three relied authors) |
| domain/service/DiscussionWriterTest.kt | retract relies on the comment author rather than the actor | deferred | `LocalDiscussionStore` (T2); the shared relied check is in the edit fake half |
| domain/service/DiscussionWriterTest.kt | status relies on the discussion starter rather than the actor | deferred | `LocalDiscussionStore` (T2). Fake half: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` (the refused half) |
| domain/service/DiscussionWriterTest.kt | reattach relies on the discussion starter rather than the actor | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | an author appearing after policy facts cannot be edited or retracted without a relied identity | deferred | also `PolicyService` (U6) over the SqlDelight role, token and audit repositories. Fake half, with the grant `checkDiscussion` would mint (ownership required, nothing relied on): `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` |
| domain/service/DiscussionWriterTest.kt | a discussion grant cannot be reused for another action | deferred | `LocalDiscussionStore` (T2). Fake half: `a_grant_for_another_action_panics` (Kotlin's `require` is a panic with its message) |
| domain/service/DiscussionWriterTest.kt | writer refuses an invalid anchor commit before storing it | deferred | asserts no directory under the filesystem store (T2). Fake half: `a_record_that_cannot_be_read_back_is_an_internal_error_before_any_write` (Kotlin's IllegalArgumentException is `ServiceError::Internal` with its message) |
| domain/service/DiscussionWriterTest.kt | writer refuses an 11-digit anchor offset before storing it | deferred | `LocalDiscussionStore` (T2); same read-back check as the row above |
| domain/service/DiscussionWriterTest.kt | a null relied field skips its check | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | a relied author is ignored on status | deferred | `LocalDiscussionStore` (T2). Fake half: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` |
| domain/service/DiscussionWriterTest.kt | transition refusals and allowed edits follow the current status | deferred | `LocalDiscussionStore` (T2). Fake half for the refusals: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` |
| domain/service/DiscussionWriterTest.kt | reattach refuses resolved and page-level discussions before reading the page | deferred | `LocalDiscussionStore` (T2). Fake half, without the page-read count: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` |
| domain/service/DiscussionWriterTest.kt | a body change between read and replace is stale discussion | deferred | `ScriptedDiscussionStore` delegates to `LocalDiscussionStore` (T2). The shared `persist` arm is in `every_store_write_arm_maps_to_its_refusal` |
| domain/service/DiscussionWriterTest.kt | a refused edit restores raw CRLF bytes with an unknown key before format | deferred | `LocalDiscussionStore` (T2). Fake half, same raw bytes: `a_refused_commit_writes_back_the_exact_prior_comment_bytes` |
| domain/service/DiscussionWriterTest.kt | start onto an existing id is an internal error | deferred | `LocalDiscussionStore` answers `Exists` (T2). Fake half: `a_start_onto_an_existing_id_returns_internal` (Kotlin's IllegalStateException is an `Internal` error with its message) |
| domain/service/DiscussionWriterTest.kt | purge publishes the surviving comments | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | purge removes the malformed comment that made a discussion unreadable | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | purge needs the marker file but does not decode it | deferred | writes the files directly (T2). Fake half: `every_store_read_arm_maps_to_its_refusal` (marker bytes `[0xff]`) |
| domain/service/DiscussionWriterTest.kt | an unknown purge keeps its tombstone and a committed purge discards it | deferred | asserts `.pbpurge.` files on disk (T2). Fake halves: `a_failed_or_panicking_commit_call_is_uncertain_and_keeps_the_files`, `a_committed_purge_keeps_its_result_whatever_the_discard_does_but_a_lost_root` |
| domain/service/DiscussionWriterTest.kt | an unknown commit emits one warning | deferred | log capture, and `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | a refused commit logs its cause after a successful undo | deferred | log capture, and `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | store write and read failures log their root, discussion, and cause | deferred | log capture, and `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | history lookup failure rolls back stored changes | deferred | `LocalDiscussionStore` (T2). Fake half, with a lookup that panics: `a_history_lookup_that_panics_is_not_committed_and_undoes_the_created_files` |
| domain/service/DiscussionWriterTest.kt | a thrown commit call keeps stored changes as uncertain | deferred | `LocalDiscussionStore` (T2). Fake half: `a_failed_or_panicking_commit_call_is_uncertain_and_keeps_the_files` |
| domain/service/DiscussionWriterTest.kt | a missing purge tombstone during undo logs an error and leaves a residual | deferred | log capture, and `LocalDiscussionStore` (T2). Fake half: `undo_returns_the_failure_that_stopped_it_and_only_a_lost_root_as_err` |
| domain/service/DiscussionWriterTest.kt | a publish failure never changes the result | deferred | `LocalDiscussionStore` (T2). Fake half: `a_publish_failure_never_changes_the_result_and_only_a_lost_root_propagates` |
| domain/service/DiscussionWriterTest.kt | a post-write publish failure turns the root unsynced once | deferred | `LocalDiscussionStore` (T2), `DiscussionDb`, `JdbcDiscussionRows` and `DbFaults` (T2). The `publishFailed` half is `synced_discussion_index::tests::publish_failed_stores_the_text_of_the_publish_failure` |
| domain/service/DiscussionWriterTest.kt | an interrupted post-write publish keeps the committed result and interrupt flag | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/DiscussionWriterTest.kt | a failed post-write reread reaches the index and still returns the commit result | deferred | log capture, and `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | an interrupted refused start still undoes cleanly | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/DiscussionWriterTest.kt | an interrupted unknown keeps the flag | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/DiscussionWriterTest.kt | an uninterrupted undo leaves the flag clear | not applicable | no cancellation input in Rust: nothing interrupts threads |
| domain/service/DiscussionWriterTest.kt | fifty concurrent starts at 199 admit exactly one | deferred | `LocalDiscussionStore` (T2). Fake half, the same 50 threads over the in-memory store: `concurrent_starts_at_199_admit_exactly_one` |
| domain/service/DiscussionWriterTest.kt | unreadable discussions count toward the page cap | `discussion_writer::tests::unreadable_discussions_count_toward_the_page_cap` | ported, same inputs and expected values over Kotlin's `FakeDiscussionIndex`, ported as `FakeIndex`. No store call is reached; the test asserts none was made |
| domain/service/DiscussionWriterTest.kt | fifty concurrent comments at 999 admit exactly one | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | a failing page count writes nothing | deferred | asserts the filesystem store's `visit` is `Absent` (T2) |
| domain/service/DiscussionWriterTest.kt | a store residual is republished from disk | deferred | `LocalDiscussionStore` (T2). Fake half: `every_store_write_arm_maps_to_its_refusal` (the residual arm publishes once) |
| domain/service/DiscussionWriterTest.kt | unknown keys survive every rewrite | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | a malformed other comment does not block writes | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | unknown entries do not count toward the comment cap | deferred | the comment count is the filesystem store's listing (T2) |
| domain/service/DiscussionWriterTest.kt | a start under a heading larger than the marker cap writes nothing | deferred | asserts the filesystem store's `visit` (T2). Fake half: `oversized_records_are_refused_before_storage` |
| domain/service/DiscussionWriterTest.kt | a reattach under a heading larger than the marker cap writes nothing | deferred | `LocalDiscussionStore` (T2) |
| domain/service/DiscussionWriterTest.kt | a comment with oversized escaped identities is refused before storage | deferred | `LocalDiscussionStore` (T2). Fake half, with an oversized body: `oversized_records_are_refused_before_storage` |
| domain/service/DiscussionWriterTest.kt | resolving a hand-placed marker ten bytes under the cap is refused | deferred | writes the marker file directly (T2) |
| domain/service/DiscussionWriterTest.kt | resolving a cap-sized marker without a final newline is refused | deferred | writes the marker file directly (T2) |
| domain/service/DiscussionWriterTest.kt | a lone surrogate label fails before any write | not applicable | a Rust `String` cannot hold the lone surrogate `\uD800`; the codec's strict-UTF-8 refusal moves to the request parser that turns JSON into text |
| domain/service/DiscussionWriterTest.kt | a refused commit republishes after a clean undo | deferred | `LocalDiscussionStore` (T2). Fake half: `a_refused_commit_writes_back_the_exact_prior_comment_bytes` |
| domain/service/DiscussionWriterTest.kt | a failed undo leaves the residual and still republishes | deferred | log capture, and `LocalDiscussionStore` (T2). Fake half: `an_undo_that_fails_errs_or_panics_still_answers_commit_failed_and_republishes`; the logged text is in `undo_returns_the_failure_that_stopped_it_and_only_a_lost_root_as_err` |
| domain/service/DiscussionWriterTest.kt | an oversized purge under a refused commit restores exact bytes | deferred | writes the file directly (T2) |
| domain/service/DiscussionWriterTest.kt | discard failure after a committed purge keeps the successful result | deferred | log capture, and `LocalDiscussionStore` (T2). Fake half: `a_committed_purge_keeps_its_result_whatever_the_discard_does_but_a_lost_root`; the logged text is in `store_answers_render_as_the_kotlin_data_class_text` |
| domain/service/DiscussionWriterTest.kt | a root lost during a committed purge discard publishes failure and propagates | deferred | `LocalDiscussionStore` (T2). Fake half: the last block of `a_committed_purge_keeps_its_result_whatever_the_discard_does_but_a_lost_root` |
| domain/service/DiscussionWriterTest.kt | a root lost during undo publishes failure and propagates | deferred | `LocalDiscussionStore` (T2). Fake half: `a_root_lost_during_the_undo_is_reported_and_propagates_without_a_publish` |
| domain/service/DiscussionWriterTest.kt | a root lost during the publish reread publishes failure and propagates | deferred | `LocalDiscussionStore` (T2). Fake half: the last block of `a_publish_failure_never_changes_the_result_and_only_a_lost_root_propagates` |
| domain/service/DiscussionWriterTest.kt | over the comment bound comment is full and purge restores readability | deferred | `LocalDiscussionStore` (T2). Fake half for the refusal: `the_refusal_codes_follow_the_discussion_state_and_the_relied_identities` |
| domain/service/DiscussionWriterTest.kt | published records equal their files at millisecond precision | deferred | `LocalDiscussionStore` (T2). Fake half: `a_start_commits_one_change_set_with_the_kotlin_message_identity_and_entry_paths` (the published marker's `created` is the clock's whole millisecond) |
| domain/service/DiscussionWriterTest.kt | the writer maps every store and page arm | deferred | `LocalDiscussionStore` (T2). Fake halves: `every_store_write_arm_maps_to_its_refusal`, `every_store_read_arm_maps_to_its_refusal`, `page_absence_is_classified` |
| frameworks/git/DiscussionWriterGitTest.kt | each action is one prefixed commit touching only its discussion | deferred | `LocalDiscussionStore` (T2), `GitCliHistoryProvider` and `GitExecutor` (`plainbase-git`), IndexHarness (T1). The prefixed message is in `a_start_commits_one_change_set_with_the_kotlin_message_identity_and_entry_paths` |
| frameworks/git/DiscussionWriterGitTest.kt | purge commits the deletion and leaves a clean worktree | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | purging an uncommitted file logs that there is no audit commit | deferred | same blockers, and log capture |
| frameworks/git/DiscussionWriterGitTest.kt | a refused start leaves no id directory | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | a symlinked collection refuses a start before git | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | a refused edit restores raw bytes and leaves HEAD unchanged | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | a page save cannot land inside a discussion commit | deferred | same blockers, and `WritePipeline` (U9). It also sees the saver BLOCKED on the monitor through `ThreadMXBean` and the Kotlin `internal` field `monitor.lock` (:920-930); the Rust lock is a private `Mutex`, so the port needs another way to observe that wait. Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on its `GitWriterHarness` over IndexHarness and the git adapter (T1, `plainbase-git`). |
| frameworks/git/DiscussionWriterGitTest.kt | concurrent page saves and discussion comments all commit | deferred | same blockers, and `WritePipeline` (U9). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on its `GitWriterHarness` over IndexHarness and the git adapter (T1, `plainbase-git`). |
| frameworks/git/DiscussionWriterGitTest.kt | unknown commit outcome keeps the discussion files | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | writer keeps files when post-update-ref hydration fails | deferred | same blockers, and log capture |
| frameworks/git/DiscussionWriterGitTest.kt | a failed born HEAD read refuses purge and restores its tombstone | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | a born HEAD misread as absent keeps the purge tombstone | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | a landed unborn first commit with an exit one empty reread keeps new files | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | writer accepts an external descendant after update-ref without undoing files | deferred | same blockers |
| frameworks/git/DiscussionWriterGitTest.kt | an external commit before hydration still publishes the discussion | deferred | same blockers |
| domain/service/DiscussionAnchorMatchesTest.kt | a new comment keeps the cached match | deferred | asserts the cached match survives the writer's comment (`markerChanged = false`). Needs `LocalDiscussionStore` (T2), `DiscussionDb` and `JdbcDiscussionRows` (T2); the writer is ported. Round 7 has since ported `AnchorMatches`, so it no longer blocks this row (Round 7 discussion internals). |
| domain/service/DiscussionAnchorMatchesTest.kt | a reattach on an unchanged page recomputes | deferred | asserts the writer's reattach drops the cached match (`markerChanged = true`). Same blockers |
| frameworks/ktor/DiscussionRoutesTest.kt | resolved discussion rejects a new comment but permits the author's edit and retract | deferred | asserts the writer's `discussion_resolved` through REST. Needs the discussion routes and the REST harness (T3) |
| frameworks/ktor/DiscussionRoutesTest.kt | page root and detail cursors preserve immediate visibility and preview ranges | deferred | asserts the writer's `page_changed` through REST, among cursor assertions. Needs the REST harness (T3) |
| frameworks/mcp/McpDiscussionTest.kt | should match REST refusal codes for stale pages and resolved discussions | deferred | asserts the writer's `page_changed` through MCP and REST. Needs the MCP and REST harnesses (T3) |
| frameworks/koin/IndexModuleWiringTest.kt | the serving projection keeps the observed graph shared and defers request-time root status | deferred | asserts the writer and the write pipeline hold one `ContentWriteMonitor` instance (:212-216); in Rust `Arc::ptr_eq` on `DiscussionWriterPorts::monitor`. Needs the composition root (`plainbase-cli`) and `WritePipeline` (U9). Round 6 U9 has since ported `WritePipeline`, so it no longer blocks this row; the test runs on the composition root (`plainbase-cli`). |
| nativeTest/frameworks/discussion/DiscussionConfigRestartNativeTest.kt | disable boot preserves authoritative bytes and history and reenable reparses and writes | deferred | writes through a `DiscussionWriter` after re-enabling (:164-171) among its `DiscussionBoot` assertions; its other row is under the DiscussionSyncState rows. Needs `DiscussionBoot`, `ConfigLoader`, `LocalDiscussionStore` and git |

Left out, read and judged to use the writer or the monitor only as setup for another subject: `DiscussionBootTest.kt`
(:711, :766-791, a writer to seed discussions), `DiscussionReadsTest.kt`, `DiscussionUnsyncedTest.kt` (:550),
`DiscussionHeapProbeTest.kt`, `DiscussionWatchFreshnessTest.kt`, `DiscussionConfigWiringTest.kt` (a `Done` as a
precondition), `GuardedDiscussionFacadeTest.kt` (its writer is the facade's collaborator), the harnesses
`DiscussionWorld.kt`, `McpDiscussionFixture.kt`, `IndexHarness.kt` (:200) and `DiscussionWriterTestSupport.kt` (the test
grant helper, ported as the tests' `write`), `WritePipelineGitConcurrencyTest.kt` (a KDoc mention), and
`DiscussionModuleTest.kt` (a monitor single for the module). `IndexCollaboratorAuthorityTest.kt` lists
`ContentWriteMonitor.kt` and the writer's declarations; the rows under "D3 error types" cover it (it checks the Kotlin source
tree). DiscussionAnchorMatchesTest's other ten tests have AnchorMatches as their subject; their rows are elsewhere in this
file. DiscussionReparseInterleavingTest's two writer rows are under
"DiscussionFullReads and SyncedDiscussionIndex". The route and MCP tests that only start or comment as setup were not
enumerated.

Rust-only tests in this unit (no Kotlin counterpart, or the fake half of a deferred row above). The D3 containment sites
each have one: the provider lookup (DiscussionWriter.kt:472-478), the commit call (:482-491), the typed catch (:494-526),
the discard (:528-542), the undo (:544-577) and the publish (:579-605). Two of those were seen red under a mutation: the
uncertain test when the `Unknown` arm also ran the undo, and the prior-bytes test when `load` did not rebuild the undo
entry (the assembly's second `take` panicked).

- `discussion_writer::tests::each_command_names_the_gate_action_that_authorizes_it`: DiscussionWriter.kt:103-111
- `discussion_writer::tests::a_start_commits_one_change_set_with_the_kotlin_message_identity_and_entry_paths`: the commit
  message (:485), the synthetic identity (:466-469), the entry paths (:632) and the millisecond records (:607)
- `discussion_writer::tests::a_retraction_rewrites_the_body_with_the_actor_label_at_a_whole_millisecond`: the retraction body
  (:270)
- `discussion_writer::tests::the_clock_is_floored_to_the_millisecond_before_the_epoch`: `toEpochMilliseconds` floors
- `discussion_writer::tests::a_history_lookup_that_panics_is_not_committed_and_undoes_the_created_files`: the lookup site;
  the undo runs
- `discussion_writer::tests::a_failed_or_panicking_commit_call_is_uncertain_and_keeps_the_files`: the commit call site and
  the `discussion_commit_uncertain` 503 (:503): no undo, as Kotlin
- `discussion_writer::tests::a_refused_commit_writes_back_the_exact_prior_comment_bytes`: the undo of a refused commit, and
  the hazard 13 rebuild at :398
- `discussion_writer::tests::an_undo_that_fails_errs_or_panics_still_answers_commit_failed_and_republishes`: the undo site's
  result and publication only. It stays green with the undo skipped, and no test observes the undo's store-error arm
  (`Ok(Err(..))` becoming the failure): only the log differs, and log capture is deferred
- `discussion_writer::tests::undo_returns_the_failure_that_stopped_it_and_only_a_lost_root_as_err`: each exit of the undo
- `discussion_writer::tests::a_root_lost_during_the_undo_is_reported_and_propagates_without_a_publish`: the typed catch
- `discussion_writer::tests::a_committed_purge_keeps_its_result_whatever_the_discard_does_but_a_lost_root`: the discard site
- `discussion_writer::tests::a_publish_failure_never_changes_the_result_and_only_a_lost_root_propagates`: the publish site,
  rule 4 at :595-597 and rule 8 (the stored text)
- `discussion_writer::tests::every_store_write_arm_maps_to_its_refusal`
- `discussion_writer::tests::every_store_read_arm_maps_to_its_refusal`
- `discussion_writer::tests::a_page_source_failure_leaves_a_start_and_a_reattach_before_any_store_write`: the page reads
  (:161, :326) outside every catch; an `AbsenceUnverified` leaves `write` as itself, with no store write, commit or
  publish. Seen red when either `pages.read(..)?` became `.unwrap_or(ContentRead::AbsenceUnknown)` (a 503 refusal
  instead)
- `discussion_writer::tests::a_failed_page_count_is_a_discussion_read_failure_before_any_store_call`: the page count
  (:164) outside every catch; the index's failure leaves `write` as `ServiceError::DiscussionReadFailed` with its root and
  reason, the variant Kotlin throws. Seen red when `page_discussion_count(..)?` became `.unwrap_or(0)` (the start
  committed) and when its failure was mapped to `Internal`
- `discussion_writer::tests::a_failed_replace_leaves_an_edit_and_a_status_change_before_the_commit`: the replace calls
  (:254, :314) are `persist` arguments; a store `Io` failure leaves `write` as `Internal` with its text, with no commit,
  undo, publish or publish failure. Seen red when the replace in `rewrite_comment`, and separately the one in
  `replace_marker`, became `.unwrap_or(StoreWrite::Missing)` (a 409 `stale_discussion` instead)
- `discussion_writer::tests::a_failed_purge_leaves_the_write_before_the_commit`: the purge call (:380), as the replace
  test. Seen red when `purge(..)?` became `.unwrap_or(StoreWrite::Missing)`
- `discussion_writer::tests::the_refusal_codes_follow_the_discussion_state_and_the_relied_identities`
- `discussion_writer::tests::oversized_records_are_refused_before_storage`
- `discussion_writer::tests::a_record_that_cannot_be_read_back_is_an_internal_error_before_any_write`
- `discussion_writer::tests::a_grant_for_another_action_panics`
- `discussion_writer::tests::a_start_onto_an_existing_id_returns_internal`
- `discussion_writer::tests::concurrent_starts_at_199_admit_exactly_one`: the shared monitor serializes writes
- `discussion_writer::tests::store_answers_render_as_the_kotlin_data_class_text`: the logged `StoreWrite` text, including
  the two strings DiscussionWriterTest asserts (:1363, :1407)
- `content_write_monitor::tests::with_lock_returns_the_block_value_and_serializes_threads`
- `content_write_monitor::tests::a_panic_inside_the_block_leaves_the_monitor_usable`: poison recovery by `into_inner`

## Round 6 U6

This unit adds `PolicyService` and the private `DiscussionOwnership` to `policy_service.rs`. Found by `rg` over
`server/src/test/kotlin/` and `server/src/nativeTest/kotlin/` for `PolicyService`, `checkRead`, `checkEdit`,
`checkCreate`, `checkManage`, `checkApprove`, `checkDiscussion`, `checkDiscussionRead`, `agentModeFor`, `policy.deny(`
and `policy.editable(`, then each hit read for whether its assertion is on the policy's output.

The ported tests run over in-test tables in place of SQLDelight on in-memory SQLite, as the SetupServiceTest port does:
`setup_service::tests::FakeStore`'s role table (mirroring `SubjectRole.sq`), `FakeTokens` (the `api_tokens` queries the
policy reaches, `insert`, `modeOf` with its active predicate and `revoke`, with `id` as primary key; the other four fail)
and `FakeAudit` (`audit_log` with `id` as primary key and `recent` as `ORDER BY ts DESC, id DESC LIMIT`). Agents are
seeded through the real `ApiTokenService::mint`, with a fixed `TokenMinter` (the Kotlin tests' object minter: the same
ids, `pb_x` and hash bytes) and `setup_service::tests::Sha256Hasher` in place of `TokenHasher`, which `mint` never calls.
Same inputs and expected values. Real-SQLite twins now cover the policy matrices in
`plainbase-store/tests/policy_matrix.rs` and the audit and remaining discussion checks in
`plainbase-store/tests/policy_services.rs`, exercising the active SQL predicates, epoch-millisecond `ts` and
`selectRecent` order. The new matrix fixture preserves the fixed Kotlin token ids, plaintext and hash bytes and
asserts six cases containing 12, 4, 7, 2, 2 and 12 checks. Reversing enforcement fails the first five cases;
omitting the revoke fails the live-agent discussion case.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/PolicyServiceTest.kt | the full role x action matrix for a Human subject | `policy_service::tests::the_full_role_x_action_matrix_for_a_human_subject`; real-SQLite twin `plainbase-store` `policy_matrix::the_full_role_x_action_matrix_for_a_human_subject` | ported |
| domain/service/PolicyServiceTest.kt | anonymous and an unknown identity (no subject_role row) deny everything | `policy_service::tests::anonymous_and_an_unknown_identity_no_subject_role_row_deny_everything`; real-SQLite twin `plainbase-store` `policy_matrix::anonymous_and_an_unknown_identity_no_subject_role_row_deny_everything` | ported |
| domain/service/PolicyServiceTest.kt | an Agent's mode maps onto the role axis: READ_ONLY -> VIEWER, PROPOSE/COMMIT -> EDITOR | `policy_service::tests::an_agents_mode_maps_onto_the_role_axis_read_only_viewer_propose_commit_editor`; real-SQLite twin `plainbase-store` `policy_matrix::an_agents_mode_maps_onto_the_role_axis_read_only_viewer_propose_commit_editor` | ported, agents `pb_READ_ONLY`, `pb_PROPOSE` and `pb_COMMIT` |
| domain/service/PolicyServiceTest.kt | checkEdit returns a grant on allow and audits exactly one 'allowed' row; checkRead audits nothing | `policy_service::tests::check_edit_returns_a_grant_on_allow_and_audits_exactly_one_allowed_row_check_read_audits_nothing` | ported |
| domain/service/PolicyServiceTest.kt | a denied mutating check audits exactly one 'denied' row before throwing | `policy_service::tests::a_denied_mutating_check_audits_exactly_one_denied_row_before_throwing` | ported; a throw is `Err(ServiceError::Denied)`, matched exactly by the `access_denied` helper |
| domain/service/PolicyServiceTest.kt | non-escalation: a 'role: admin' claim has ZERO effect: privilege is only the subject_role row | `policy_service::tests::non_escalation_a_role_admin_claim_has_zero_effect_privilege_is_only_the_subject_role_row`; real-SQLite twin `plainbase-store` `policy_matrix::non_escalation_a_role_admin_claim_has_zero_effect_privilege_is_only_the_subject_role_row` | ported. The Kotlin name has an em dash where this row has a colon |
| domain/service/CheckApproveMatrixTest.kt | ADMIN gets an ApproveGrant and the audit row is action=APPROVE decision=allowed | `policy_service::tests::admin_gets_an_approve_grant_and_the_audit_row_is_action_approve_decision_allowed` | ported |
| domain/service/CheckApproveMatrixTest.kt | VIEWER, EDITOR, every agent mode, and Anonymous are DENIED: the deny row is written BEFORE the throw | `policy_service::tests::viewer_editor_every_agent_mode_and_anonymous_are_denied_the_deny_row_is_written_before_the_throw` | ported; Kotlin's two `toSet()` equalities are `all` over the six rows. Both follow the six-row length assertion, so the rows are non-empty and `all` equals the set check; a missing or extra row fails the length check in both. The Kotlin name has an em dash |
| domain/service/CheckApproveMatrixTest.kt | OFF mode (enforced=false) authorizes EVERY principal incl. Anonymous (the E1 short-circuit) | `policy_service::tests::off_mode_enforced_false_authorizes_every_principal_incl_anonymous_the_e1_short_circuit`; real-SQLite twin `plainbase-store` `policy_matrix::off_mode_enforced_false_authorizes_every_principal_incl_anonymous_the_e1_short_circuit` | ported |
| domain/service/DiscussionPolicyTest.kt | subject conversion matches persisted discussion digests | `subject_key::tests::subject_conversion_matches_persisted_discussion_digests` | ported earlier (`ledger/domain/principal.md`); it calls only `SubjectKey.of` |
| domain/service/DiscussionPolicyTest.kt | viewer ownership allows only matching mutations and records one decision | `policy_service::tests::viewer_ownership_allows_only_matching_mutations_and_records_one_decision` | ported; the `[denied, allowed]` order is the `id DESC` tie-break, every `ts` being the fixed clock's |
| domain/service/DiscussionPolicyTest.kt | human discussion matrix keeps edits author-owned and viewer status starter-owned | `policy_service::tests::human_discussion_matrix_keeps_edits_author_owned_and_viewer_status_starter_owned` | ported, 20 rows |
| domain/service/DiscussionPolicyTest.kt | agent mode remains live and separate from the human DISCUSS role | `policy_service::tests::agent_mode_remains_live_and_separate_from_the_human_discuss_role`; real-SQLite twin `plainbase-store` `policy_matrix::agent_mode_remains_live_and_separate_from_the_human_discuss_role` | ported |
| domain/service/DiscussionPolicyTest.kt | off-mode anonymous bypasses ownership and purge with no relied fact | `policy_service::tests::off_mode_anonymous_bypasses_ownership_and_purge_with_no_relied_fact` | ported |
| domain/service/DiscussionPolicyTest.kt | off-mode agents still require live tokens and discussion mode capability | `policy_service::tests::off_mode_agents_still_require_live_tokens_and_discussion_mode_capability` | ported, 2 allowed and 8 denied rows |
| domain/service/DiscussionPolicyTest.kt | configured disable precedes mode role and ownership for every known-root write | `policy_service::tests::configured_disable_precedes_mode_role_and_ownership_for_every_known_root_write` | ported; the predicate-call counter is a shared `AtomicUsize`, and one `TestIdProvider` sequence is shared by every policy as in Kotlin, so audit ids never collide. Seen red when `object_backend_of` was asked after `discussions_enabled_of` |
| domain/service/DiscussionPolicyTest.kt | null-root missing facts preserve caller permissions without consulting topology | `policy_service::tests::null_root_missing_facts_preserve_caller_permissions_without_consulting_topology` | ported, with the real `RootRegistry` and `Root::new` for the exact predicate |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | checkApprove enforced deny+allow holds natively | `policy_service::tests::check_approve_enforced_deny_allow_holds_natively` | ported, same assertions. Kotlin mints the agent with the CSPRNG `ApiTokenMinter` and label `ci`; a fixed id (`pb_ci`) and the shared helper's label `agent` stand in, and the policy never reads the label. The native-image concern (in-image SQLite) belongs to the store's repositories; the Rust test is native code under `cargo test` already |
| domain/service/DiscussionWriterTest.kt | an author appearing after policy facts cannot be edited or retracted without a relied identity | deferred | the subject is `DiscussionWriter` refusing a grant whose ownership was required but relied on nothing; the grant comes from a real `checkDiscussion` over SQLDelight. Needs `DiscussionWriter` (U7) and its writer fixture (T2) |
| frameworks/koin/DiscussionConfigWiringTest.kt | production policy and facade honor disabled detail and PURGE with an enabled sibling | deferred | gets `PolicyService` from the Koin module built from config. Needs the composition root (`plainbase-cli`) and `ConfigLoader` (`plainbase-config`). Also a row under "D3 error types" |
| GrantUnforgeabilityTest.kt | no production file outside PolicyService mints a grant or calls grantForTests* | `capabilities::the_capabilities_cannot_be_forged`, `release_graph::release_graph_excludes_test_mint` | Ported. The probes check grant and mint construction from outside the crate and test factory availability without `test-mint`. The graph check covers normal/build targets. See `principal.md` for the scope and residues. The production mint sites are `PolicyService::gate` and `PolicyService::check_discussion`, each building `GrantMint { _private: () }` after its allowed row. |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` names `PolicyService.kt` (:4422). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` names `PolicyService`, its companion and `DiscussionOwnership` (:4585-4587). Checks the Kotlin source tree, not behavior |

Left out, read and judged to use `PolicyService` only as wiring for another subject: the harnesses (IndexHarness,
RestHarness, AuthRouteHarness, McpDiscussionFixture, NativeRestWiring), IndexBuilderCheckpointTest (its `services()`
builds the route graph for an alias-redirect assertion), the facade and route suites (RootPolicyAuthzMatrixTest,
AuthMatrixTest, ProposalAuthzRouteTest, GuardedAdminFacadeTest, AgentDirectCommitAuthzRouteTest,
PublicAllowlistLetsLoginThroughTest, ProposalApplyAuthzRouteTest, DisableUserAtomicTest, ProposalApplyRootPinTest,
GuardedDiscussionFacadeTest, DiscussionRoutesTest, GuardedApplicationFactoryTest), whose rows elsewhere in this ledger
name the facade, route and harness blockers (the rows that also named `PolicyService` are re-pointed),
SqlDelightApiTokenRepositoryTest (`PolicyService` only in a comment) and RuntimeCompositionArchitectureTest (a text check
of the `SecurityAssembly` signature).

Rust-only tests in this unit (no Kotlin counterpart), one per `Err` path and ordering rule read from the Kotlin source:

- `policy_service::tests::a_decision_row_that_cannot_be_written_is_internal_on_both_paths`: a failing `record` on a deny
  (PolicyService.kt:247) and on an allow (:241, :122) is `Internal`, so no `Denied` goes out without its row and no grant
  without its row. Seen red when `denied` dropped the record failure and returned `Denied`
- `policy_service::tests::a_role_lookup_failure_is_internal_and_writes_no_row`: a role-table `StoreError` (:234, :253)
- `policy_service::tests::off_mode_check_read_skips_the_role_lookup_but_the_mutating_gate_does_not`: `allows`
  short-circuits on `!enforced` (:252-253) while `gate` always asks (:234). Seen red when `allows` read the role first
- `policy_service::tests::a_blank_subject_key_is_internal_and_writes_no_row`: `SubjectKey.of` failing at :151, before the
  allowed row
- `policy_service::tests::the_gate_denies_authn_before_an_uneditable_root_and_the_root_before_the_matrix`: the three arms
  of :213-225 and their rooted audit strings; a gate with no write class skips the root
- `policy_service::tests::deny_records_one_denied_row_and_editable_audits_nothing`: `deny` (:194-195) and `editable` (:206)
- `policy_service::tests::a_preview_read_fails_with_its_topology_reason_and_discussion_reads_write_no_row`: :166-174
- `policy_service::tests::off_mode_a_revoked_agent_is_denied_for_policy_before_the_root_topology`: the
  `principal is Principal.Agent && mode == null` arm of :112, which only decides the reason in off mode on an
  object-backed or discussions-disabled root (elsewhere the role check or `agentCanDiscuss` also denies POLICY), for every
  discussion action; a live agent on the same roots gets the topology reason. Kotlin denies POLICY, as the validator
  confirmed by differential. Seen red when `|| (is_agent && mode.is_none())` was deleted: the reason became `DiscussionsUnsupported`,
  and no other policy test failed

## Round 6 U8

This unit adds `IndexBuilder`, `IndexBuilderSource` (Kotlin's nested `IndexBuilder.Source`), `IndexBuilderPorts`,
`IndexBuilderError` and `PublicationListener` (`index_builder.rs`), and the absence pass in the child module
`index_builder/absence_pass.rs`: the capabilities `PassStamps` and `BindingWitness` and the stages `Captured`, `Scanned`
and `Applied`. It adds the inferred mints `AbsenceProof::epoch`, `object_list` and `git` (`root/absence_proof.rs`),
gives `ObservationEpoch::scanned` a `&PassStamps` parameter (`root/observation_epoch.rs`), and narrows
`IndexIdentityAssignments::resolve_identities` to `&BindingWitness`. The compile-fail probes are in
`crates/plainbase-domain/tests/capabilities.rs` with their cases and `.stderr` snapshots under `tests/compile_fail/`.

Found by `rg` over both test trees for `IndexBuilder`, `rebuild(`, `rebuildAfterCreate`, `reindex(`,
`rebuildSearchIndex`, `renderPreview`, `PublicationListener`, `AbsencePass`, `InferredProofMint`,
`AbsenceProof.inferred`, `PassStamps`, `confirmEpochs`, `publishLimbo`, `CORPUS_MISSING` and the builder's log texts
("LIMBO:", "scanned to ZERO pages", "identity issue(s) this pass", "publication listener failed", "retained its git
checkpoint"), then by file name for every `IndexBuilder*Test` and `Absence*Test`. Each hit was read for whether its
assertion is on this unit's output. Every builder and absence test runs on IndexHarness, AbsenceWorld,
ObjectAbsenceWorld or a graph of real adapters of its own (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight
repositories), which wait for the testkit unit (T1); a REST or Ktor harness waits for T3. Where only ported code is
needed the test is ported; where the behavior can be driven over in-crate fakes, a Rust-only test pins it and the row
names it.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/IndexBuilderCheckpointTest.kt | a MATERIALIZED page moved while the server was down records its alias from the checkpoint; the old URL 301s | deferred | needs its own `RestartableHarness` over real adapters (T1) and a Ktor test application for the 301 (T3). The builder's half (the first pass compares against the checkpoint and registers the move alias) is pinned by the Rust-only `index_builder::tests::the_first_pass_reads_the_checkpoint_and_later_passes_the_previous_snapshot`. Also a row in `page.md`, `repository.md`, `service.md` |
| domain/service/IndexBuilderCheckpointTest.kt | companion (§5.2 trade-off pinned): an UNMATERIALIZED page moved while down gets a fresh id and no alias | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`), which the testkit provides (T1). Also a row in `page.md` |
| domain/service/IndexBuilderCheckpointTest.kt | advisory: a checkpoint deleted before startup degrades to exactly the pre-Phase-2 behavior | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`), which the testkit provides (T1). Also a row in `page.md` |
| domain/service/IndexBuilderCheckpointTest.kt | advisory: garbage checkpoint rows load as the empty checkpoint - rebuild succeeds, no alias, no error | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`), which the testkit provides (T1). Also a row in `page.md` |
| domain/service/IndexBuilderCheckpointTest.kt | the checkpoint listener upserts on every publish, with collision losers checkpointed as null | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`), which the testkit provides (T1). Also a row in `repository.md`, `service.md` |
| domain/service/IndexBuilderConcurrencyTest.kt | concurrent readers always see a complete old-or-new snapshot across rebuilds | deferred | needs IndexHarness (T1). Also a row in `page.md` |
| domain/service/IndexBuilderConcurrencyTest.kt | rebuilds serialize: a slow earlier rebuild cannot clobber a later one | deferred | needs IndexHarness (T1). |
| domain/service/IndexBuilderConcurrencyTest.kt | a 1,000-page corpus indexes in under 5 seconds | deferred | needs IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | golden URL set: the complete fixture page->url map matches §A4 construction | deferred | needs IndexHarness (T1). Also a row in `page.md`, `service.md` |
| domain/service/IndexBuilderFixtureTest.kt | every page has a stable id, and byRootedId/byPath/byUrlPath agree | deferred | needs IndexHarness (T1). Also a row in `page.md`, `service.md` |
| domain/service/IndexBuilderFixtureTest.kt | notes/deeply/nested/folder/treasure.md is nested correctly with the full slugified URL | deferred | needs IndexHarness (T1). Also a row in `page.md`, `service.md` |
| domain/service/IndexBuilderFixtureTest.kt | redirect_from on deploy-guide registers an alias through the same URL construction | deferred | needs IndexHarness (T1). Also a row in `service.md` |
| domain/service/IndexBuilderFixtureTest.kt | one pass: each file read once, frontmatter values parsed once, and each page rendered once | deferred | needs IndexHarness (T1). Also a row in `service.md` |
| domain/service/IndexBuilderFixtureTest.kt | a page removed between the tree walk and its classified read is skipped without minting identity | deferred | needs IndexHarness (T1). Also a row in `service.md` |
| domain/service/IndexBuilderFixtureTest.kt | a root that disappears during page reads carries its last-good section and becomes unavailable | deferred | needs IndexHarness (T1). Also a row in `service.md` |
| domain/service/IndexBuilderHistoryBatchTest.kt | rebuild calls lastCommits exactly once regardless of page count, never log per page | deferred | needs IndexHarness (T1) over a temp tree. The same counting history provider and page counts (3, 30) over a fake store pin it in the Rust-only `index_builder::tests::a_rebuild_calls_last_commits_exactly_once_regardless_of_page_count_never_log_per_page` |
| domain/service/IndexBuilderHistoryBatchTest.kt | reindex(target) does one bounded log(path,1) lookup, never an unbounded lastCommits scan | deferred | needs IndexHarness (T1). Pinned over a fake store by the Rust-only `index_builder::tests::a_reindex_does_one_bounded_log_lookup_never_an_unbounded_last_commits_scan` (path and `limit = 1` asserted) |
| domain/service/IndexBuilderHistoryCoherenceTest.kt | after a save the published page snapshot's commit matches its content_hash epoch | deferred | needs IndexHarness (T1). Also a row in `model.md` |
| domain/service/IndexBuilderListenerTest.kt | listeners receive the snapshot that was JUST published, after publication | deferred | needs IndexHarness (T1) over a temp tree. Its assertions (the listener gets the snapshot just published, `current` answers it during the callback, each pass hands over a new snapshot) are pinned over fakes by the Rust-only `index_builder::tests::a_listener_reads_current_while_it_runs_and_sees_the_snapshot_it_was_handed`, which also proves the holder's lock is free while a listener runs |
| domain/service/IndexBuilderListenerTest.kt | exception policy: a throwing listener is contained - rebuild returns, the snapshot stands, later listeners run | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `index_builder::tests::a_failing_or_panicking_listener_is_contained_and_the_later_listeners_run` (a returned failure and a panic, the D3 containment site IndexBuilder.kt:663-673). Also a row in `page.md` |
| domain/service/IndexBuilderMultiRootTest.kt | duplicate source roots are rejected before scan order can choose an accidental winner | `index_builder::tests::duplicate_source_roots_are_rejected_before_scan_order_can_choose_an_accidental_winner` | ported. Kotlin builds the source over a `LocalContentStore` it never reads; the assertion is on the constructor alone, so the Rust source is a fake store and the same `shouldContain` text is asserted, plus the exact Kotlin message |
| domain/service/IndexBuilderMultiRootTest.kt | a source unknown to the registry rank is rejected instead of silently becoming highest priority | `index_builder::tests::a_source_unknown_to_the_registry_rank_is_rejected_instead_of_silently_becoming_highest_priority` | ported, as the row above: the same `shouldContain` text, plus the exact Kotlin message |
| domain/service/IndexBuilderMultiRootTest.kt | the same id at the SAME relative path in two roots is legal per-root: BOTH keep it, no contest, no crash | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | different-path cross-root duplicate: BOTH roots keep the id, and registry order never takes it from either | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | R29 (STOP-4 arm 2): a full pass over two roots sharing an id binds BOTH and never refuses a foreign-root path | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | the prior-owner case (two checkouts of one repo): each root keeps the id under its OWN binding, no reassign | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | an id_map-ONLY page in one root keeps its permalink when another root's file carries the same id | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | registry order does not decide identity: with the registry flipped, both roots STILL keep the shared id | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | needs its own `World` over real adapters (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | a page keeps its frontmatter id even when its stale id_map row names an id another root just claimed | deferred | needs its own `World` over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | a main-only pass leaves an unscanned root's identical-id binding untouched, and both roots keep the id | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | both roots on disk with the same id: a full pass keeps each root's page under its own binding | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | D-C4-10: an UNAVAILABLE root's page is carried WITH its id even when a scanned root now holds the same id | deferred | needs its own `World` over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | R17: a carried down-root page whose bare id a scanned root now holds SURVIVES the snapshot (nothing filters a carry) | deferred | needs its own `World` over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | a live main claim coexists with an UNREGISTERED root's identical-id binding - no supersede, no issue (D2) | deferred | needs its own `World` over real adapters (T1). Also a row in `model.md` |
| domain/service/IndexBuilderMultiRootTest.kt | detached/re-add is per-root: a re-added root's page keeps its own id, whatever a live claimant elsewhere holds | deferred | needs its own `World` over real adapters (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | per-root URL space: identical slugs in two roots BOTH keep their urlPath and emit DISTINCT root-qualified urls (C3) | deferred | needs its own `World` over real adapters (T1). Also a row in `model.md`, `page.md`, `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | lowercase rescue is scoped per root: a case-variant in one root never rescues in the other | deferred | needs its own `World` over real adapters (T1). Also a row in `page.md` |
| domain/service/IndexBuilderMultiRootTest.kt | R19: a cross-root 'move' records NO alias - a bare-id cross-root move is undecidable (per-root identity, C5) | deferred | needs its own `World` over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | R19: a SAME-root move still records its alias in that root's namespace | deferred | needs its own `World` over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | the rooted checkpoint closes a down-time SAME-root move: the first rebuild aliases from the persisted (root, url) | deferred | needs its own `World` over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderMultiRootTest.kt | link reports are rooted: identical relative paths in two roots never merge their failures (the codex confirm-round pin) | deferred | needs its own `World` over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderReindexConcurrencyTest.kt | a reindex cannot regress the engine behind a concurrent watcher rebuild's newer snapshot | deferred | needs IndexHarness (T1). Also a row in `service.md` |
| domain/service/IndexBuilderReindexTargetedTest.kt | reindex(target) re-renders exactly one page and shares every other page instance | deferred | needs its own `ReindexHarness`, built directly over real adapters (T1), counting Flexmark renders. The shared instances (`Arc::ptr_eq`) and the one re-render are pinned over fakes by the Rust-only `index_builder::tests::reindex_replaces_one_page_shares_the_rest_and_notifies_after_the_store`. Also a row in `service.md` |
| domain/service/IndexBuilderReindexTargetedTest.kt | reindex's render, search, AND checkpoint work are independent of corpus size | deferred | needs its own `ReindexHarness`, built directly over real adapters (T1). Also a row in `repository.md`, `service.md` |
| domain/service/IndexBuilderReindexTargetedTest.kt | a full rebuild DOES write the checkpoint once - proving the reindex asymmetry | deferred | needs its own `ReindexHarness`, built directly over real adapters (T1). |
| domain/service/IndexBuilderReindexTargetedTest.kt | reindex throws IllegalStateException on a vanished save-path page (never a silent no-op) | deferred | needs its own `ReindexHarness`, built directly over real adapters (T1). The refusal is an `Err` here (D3: WritePipeline.kt:262-269 absorbs it), pinned with its Kotlin message by the Rust-only `index_builder::tests::reindex_refuses_with_the_kotlin_messages`. Also a row in `service.md` |
| domain/service/IndexBuilderReindexTargetedTest.kt | a page save precomputes that page with watcher events disabled | deferred | needs its own `ReindexHarness`, built directly over real adapters (T1), and the discussion adapters (T2). Also a row in `service.md` |
| domain/service/IndexBuilderReindexTargetedTest.kt | a failing search sync never loses the page precompute | deferred | needs its own `ReindexHarness`, built directly over real adapters (T1). Also a row in `service.md` |
| domain/service/IndexBuilderRescanTest.kt | slug collision: raw-byte-order winner owns the path; loser is id-only with a persisted issue | deferred | needs IndexHarness (T1). Also a row in `model.md`, `page.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | a page and a sibling folder sharing a slug both resolve - no collision (ADR-0002) | deferred | needs IndexHarness (T1). Also a row in `model.md`, `page.md` |
| domain/service/IndexBuilderRescanTest.kt | move alias: re-index after a move records old path -> id; a second move collapses the chain | deferred | needs IndexHarness (T1). Also a row in `page.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | a move alias never displaces a new live canonical that claims the vacated path | deferred | needs IndexHarness (T1). Also a row in `model.md`, `page.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | a pasted copy does NOT take an UNMATERIALIZED page's id: the previously-bound path keeps it (master plan 5.2) | deferred | needs IndexHarness (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | two files swapping ids: the claimant reassigns and the abandoned id is RETIRED, not handed over | deferred | needs IndexHarness (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | a slug-only change is a move too: editing frontmatter slug records the old canonical path | deferred | needs IndexHarness (T1). Also a row in `page.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | live canonical shadows an alias: the alias is dropped and a redirect_conflict issue persisted | deferred | needs IndexHarness (T1). Also a row in `model.md`, `page.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from claiming a live canonical path is refused with a redirect_conflict issue | deferred | needs IndexHarness (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from registers and survives a rescan; scalar form is accepted (the §C2 list collapse) | deferred | needs IndexHarness (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | redirect_from onto a path already aliased to a DIFFERENT page names the incumbent's BARE id, not its RootedPageId | deferred | needs IndexHarness (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | the first page claiming a redirect_from keeps it when another page makes the same claim | deferred | needs IndexHarness (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexBuilderRescanTest.kt | an NFC scan collision is persisted as a path_collision identity issue | deferred | needs IndexHarness (T1). Also a row in `model.md` |
| domain/service/IndexBuilderNativeTest.kt | rebuild publishes a snapshot with canonical URLs and a rescan after a move records the alias | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`), which the testkit provides (T1). It is a native-image test (`@Tag("native")`). Also a row in `page.md`, `service.md` |
| domain/service/AbsenceAuthorityTest.kt | the handbook decoy: a 3-page scan of a DIFFERENT tree reaps NOTHING from the 497 rows it cannot see | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `service.md` |
| domain/service/AbsenceAuthorityTest.kt | partial restore: 40 pages of 1000 come back, and the other 960 rows survive it | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | limbo SELF-HEALS on reappearance: the restore finishes, and no code runs | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | inode reuse + a ZERO-page scan reaps nothing - and 'this process saw the corpus once' is not evidence | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `service.md` |
| domain/service/AbsenceAuthorityTest.kt | a legitimate delete on a root NOBODY IS WATCHING does not converge - it lands in limbo, and only evidence buys it back | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | a copied id in ANOTHER root does NOT steal an UNWITNESSED, UNMATERIALIZED incumbent - root-scoping protects it | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | a materialized copy in another root does NOT steal the id - the bind is root-scoped, so both roots keep it | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | an external id: change TOMBSTONES the displaced id - /p/{root}/{oldId} is 410-able, not a 404 | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | path reuse preserves the old permalink: a DIFFERENT page at the same path takes a fresh id, the tombstone stands | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | a copied file carrying a RETIRED id does NOT steal it - a tombstoned id is reserved forever | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | a page returning to its OWN (root, path) RECLAIMS its retired id - the one return that carries its own evidence | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | an UNMATERIALIZED binding survives a wrong reap - the case where a hard delete would have been forever | deferred | needs AbsenceWorld (T1). |
| domain/service/AbsenceAuthorityTest.kt | a revocation committed BEFORE the reap transaction yields ZERO deletes | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | a proof minted for root A cannot retire anything in root B - no cross-root replay | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | a live X in root B does NOT refute root A's retirement of X - the per-root witness (R11 wedge-fix) | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `root.md` |
| domain/service/AbsenceAuthorityTest.kt | SEEING the page refutes an INFERRED absence, and refutes a CAUSED one NOT AT ALL - the fault line is the source | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `root.md` |
| domain/service/AbsenceAuthorityTest.kt | a proof whose binding no longer carries that id retires NOTHING - the page at that path is someone else's now | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | bind REFUSES a retired id for another page of the SAME root - the tombstone reservation is per-root (C5) | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | an advances-only call (no proofs) still runs the transaction and lands the checkpoint - the widened early return | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | an advance whose token matches lands; one whose token was revoked does not - the same compare a proof rides | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceAuthorityTest.kt | gitHead round-trips through upsert - a later advance overwrites the recorded head | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/AbsenceInterleavingHarnessTest.kt | C5.1 confirmation advances freshness before stale proof apply, with a positive reap control | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `service.md` |
| domain/service/AbsenceInterleavingHarnessTest.kt | EPOCH provenance - the stale-discard line names EPOCH | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `service.md` |
| domain/service/AbsenceInterleavingHarnessTest.kt | CARRY - a root skipped this pass keeps EVERY page of its last-good section, by count and by identity | deferred | needs AbsenceWorld (T1). Also a row in `service.md` |
| domain/service/AbsenceInterleavingHarnessTest.kt | CONTROL ($source) - with NO event injected the pass DOES reap; without this the matrix passes vacuously | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `service.md` |
| domain/service/AbsenceInterleavingHarnessTest.kt | $source: $event at $boundary reaps NOTHING - evidence gathered before it authorizes nothing after | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `service.md` |
| domain/service/EpochMintRestoreRaceTest.kt | a restore's re-bind at the EPOCH mint's durable read does NOT reap the re-created binding or its dirty_page | deferred | needs AbsenceWorld (T1). |
| domain/service/EpochMintRestoreRaceTest.kt | a restore's re-bind in the (scan-end -> stamp) window does NOT reap the re-created binding or its dirty_page | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a git-committed offline delete converges on the next boot - the range proves it, no epoch required | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a hidden git deletion retains its binding and checkpoint warns once then retires when re-included | deferred | needs AbsenceWorld (T1) and a reinclude between passes. The stall half (no advance while a deleted durable path is hidden; one WARN per root) is pinned in part by the Rust-only `index_builder::tests::a_hidden_deleted_path_withholds_the_git_advance` |
| domain/service/GitAbsenceConvergenceTest.kt | force-retiring a hidden git deletion lets the retained checkpoint advance | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/GitAbsenceConvergenceTest.kt | a deletion without an ancestral checkpoint or epoch remains limbo after re-inclusion | deferred | needs AbsenceWorld (T1). Also a row in `service.md` |
| domain/service/GitAbsenceConvergenceTest.kt | git mv does not split the permalink - the D-side proof is refuted by the witness that read the new path | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a non-descendant head mints nothing and advances nothing - a rewritten history idles the oracle | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a range-deleted path in unread mints no cover and withholds the advance - an unknown is not a fact | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | an empty effective reap set still advances the checkpoint - a restored file must not pin the range | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a HEAD that moves during the pass yields no proof and no advance - the bracket | deferred | needs AbsenceWorld (T1). The bracket (pre-head at capture, post-head after the scan, no proof and no advance when it moved) is pinned over fakes by the Rust-only `index_builder::tests::the_git_bracket_reads_the_pre_head_at_capture_and_the_post_head_after_the_scan` |
| domain/service/GitAbsenceConvergenceTest.kt | a revoke from OUTSIDE the pass drops the git proof AND its advance in the same transaction | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/GitAbsenceConvergenceTest.kt | a break landing between the SCAN and the MINT drops the git proof AND its advance - the stamp precedes the evidence | deferred | needs AbsenceWorld (T1) and the SQLDelight retirement store, whose apply-time compare drops the proof. The pass's half (the GIT proof and advance keep the stamps captured before the scan, so the compare can see the break) is pinned by the Rust-only `index_builder::tests::a_git_proof_carries_the_stamps_captured_before_the_scan_not_the_ones_landing_during_it` |
| domain/service/GitAbsenceConvergenceTest.kt | a root marked UNAVAILABLE after the scan drops the git proof AND withholds its advance - a lost root has no standing | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/GitAbsenceConvergenceTest.kt | a mark landing between the CALL and the apply TRANSACTION still drops the proof - standing is read inside the boundary | deferred | needs AbsenceWorld (T1). Also a row in `repository.md` |
| domain/service/GitAbsenceConvergenceTest.kt | an observed root's FIRST pass still baselines - the epoch it opens IS this pass's own observation | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a WATCHED root converges an offline git rm - the production boot, end to end | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a baseline is recorded on first sight and proves nothing - pre-upgrade offline deletes stay in limbo | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a baseline is NOT recorded from an incomplete scan - G3 is uniform, the baseline included | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | oldHead == postHead mints nothing and advances nothing - a checkpoint already at HEAD is idle | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | crash BEFORE the apply commits re-derives an equivalent proof from the unmoved checkpoint | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | crash AFTER the apply commits does not re-derive - the range is consumed | deferred | needs AbsenceWorld (T1). |
| domain/service/GitAbsenceConvergenceTest.kt | a history=off (NoOp) local root is never asked for currentHead/isAncestor/deletedIn - the enabled gate | deferred | needs AbsenceWorld (T1). |
| domain/service/ObservationEpochConvergenceTest.kt | an ONLINE DELETE inside an unbroken epoch REAPS - the binding retires, the checkpoint and the search row go with it | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `root.md`, `service.md` |
| domain/service/ObservationEpochConvergenceTest.kt | RESTART into a decoy tree: the OPENING scan mints NO proofs, and looking twice does not promote it | deferred | needs AbsenceWorld (T1). Also a row in `repository.md`, `root.md` |
| domain/service/ObservationEpochConvergenceTest.kt | RUNNING SERVER, tree swapped under it: the store's OWN probe rebinds, the epoch dies, and 20 rows survive | deferred | needs AbsenceWorld (T1). Also a row in `root.md` |
| domain/service/ObservationEpochConvergenceTest.kt | a delete STORM that overflows the queue does NOT reap - past the overflow bound, `rm -rf` and an unmount are the same | deferred | needs AbsenceWorld (T1). Also a row in `root.md` |
| domain/service/ObservationEpochConvergenceTest.kt | a SMALL delete inside the epoch reaps even while its neighbours were never witnessed - authority is per-BINDING | deferred | needs AbsenceWorld (T1). Also a row in `root.md` |
| domain/service/ObservationEpochConvergenceTest.kt | an INCOMPLETE scan (a subtree the walk could not see) mints no proofs - a view with holes is not a corpus | deferred | needs AbsenceWorld (T1). Also a row in `root.md` |
| domain/service/ObservationEpochConvergenceTest.kt | a MATERIALIZED page the epoch reaped and the operator restores RECLAIMS its own id - the permalink round-trips | deferred | needs AbsenceWorld (T1). Also a row in `root.md` |
| domain/service/ObservationEpochConvergenceTest.kt | an UNMATERIALIZED page the epoch reaped comes back as a NEW page - and its old permalink is a 410, never a 404 | deferred | needs AbsenceWorld (T1). Also a row in `root.md` |
| domain/service/OnlineMoveIdentityTest.kt | an ONLINE MOVE under an unbroken epoch PRESERVES the page's id - the id travels with its frontmatter | deferred | needs AbsenceWorld (T1). |
| domain/service/OnlineMoveIdentityTest.kt | an UNMATERIALIZED page still SPLITS on a move, and SOFT-retires - the honest residue, pinned on purpose | deferred | needs AbsenceWorld (T1). |
| domain/service/RootDeleteAuthorityTest.kt | a scan that vanishes MID-WALK and returns SHORT gets NO delete authority: the section carries, the checkpoints stay | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`, `Fts5SearchProvider`), which the testkit provides (T1). Also a row in `repository.md`, `service.md` |
| domain/service/RootDeleteAuthorityTest.kt | a LIVE root whose scan FAILS fails that root's pass, not the rebuild - the other roots still index | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`, `Fts5SearchProvider`), which the testkit provides (T1). Also a row in `service.md` |
| domain/service/RootDeleteAuthorityTest.kt | a root that scans to ZERO pages with durable rows, whose corpus we never saw, is a BROKEN VIEW: nothing is deleted | deferred | needs its `AuthorityWorld` (T1). The CORPUS_MISSING tripwire and limbo are pinned in part by the Rust-only `index_builder::tests::a_root_that_scans_to_zero_pages_with_durable_rows_is_a_broken_view_unless_its_corpus_was_seen`. Also a row in `repository.md`, `service.md` |
| domain/service/RootDeleteAuthorityTest.kt | a watched drain without an accepted proof does NOT reap - it remains in LIMBO | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`, `Fts5SearchProvider`), which the testkit provides (T1). Also a row in `repository.md`, `service.md` |
| domain/service/RootDeleteAuthorityTest.kt | a cross-root 'move' is UNDECIDABLE: the drained root fails closed and its binding survives in limbo, unstolen | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`, `Fts5SearchProvider`), which the testkit provides (T1). |
| domain/service/RootDeleteAuthorityTest.kt | a FRESH empty root trips nothing: with no durable rows there is no corpus to lose, and empty must be allowed | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`, `Fts5SearchProvider`), which the testkit provides (T1). |
| domain/service/RootDeleteAuthorityTest.kt | a search REINDEX during an outage keeps the unscanned root's engine rows - a reindex is not a mass delete | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`, `Fts5SearchProvider`), which the testkit provides (T1). Also a row in `service.md` |
| domain/service/UnreadPageIsNotAbsentTest.kt | a page the WALK saw and the READ could not produce is LIMBO, never a reap - an unknown is not a fact | deferred | needs AbsenceWorld (T1). Also a row in `root.md` |
| frameworks/ktor/AbsenceUnverifiedWireTest.kt | limbo SELF-HEALS on reappearance: the 503 becomes a 200 with no operator action and no code run | deferred | asserts `limbo.count(main)` is 0 (:177) after the rebuild that witnesses the page again, the set `publishLimbo` republishes (IndexBuilder.kt:538-544); the 503 and the 200 are the REST funnel's. Needs the REST harness (T3) |
| frameworks/ktor/AbsenceUnverifiedWireTest.kt | /healthz reports the per-root limbo count on a root that is otherwise perfectly healthy | deferred | asserts `available: true` and `limbo: 1` (:186-187) after a seen corpus scans to zero pages, which is `publishLimbo` leaving the root unmarked (IndexBuilder.kt:553-556, the corpus-seen hint), then `limbo: 0` and `limbo.count(main)` 0 after the page returns (:193-194). Needs the REST harness and the health route (T3). The seen-corpus half is pinned over fakes by the Rust-only `index_builder::tests::a_root_that_scans_to_zero_pages_with_durable_rows_is_a_broken_view_unless_its_corpus_was_seen` |
| domain/service/IndexContentPolicyTest.kt | a visible duplicate cannot displace a hidden materialized incumbent and reinclude restores it | deferred | needs IndexHarness (T1). Also a row in `service.md` |
| domain/service/IndexContentPolicyTest.kt | an all-hidden root stays healthy and reinclude keeps the durable id | deferred | needs IndexHarness (T1). |
| domain/service/IndexPublicationStateTest.kt | should publish updated content without an obsolete plural observation read | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`), which the testkit provides (T1). Also a row in `page.md`, `repository.md`, `service.md` |
| domain/service/IndexPublicationStateTest.kt | should propagate required singular observation failure and recover on retry | deferred | needs its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, `SqlDelight`), which the testkit provides (T1). Also a row in `page.md`, `repository.md`, `service.md` |
| domain/service/MultiRootCorpusPerfTest.kt | 1,000 pages in 1 root vs 3: rebuild / create / render (ratios recorded, the 1-root literals gated) | deferred | needs IndexHarness (T1). Also a row in `model.md`, `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | lexical scanner characterization | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | service non-class declaration inventory | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | source-index semantic characterization | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | source-index exact independent fixtures | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | source-index alias, generic, and scoped type references remain discriminating | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | callback type regions preserve consumer scope and alias resolution | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | source-index callback regions and erased constructor results stay bounded | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | reader direct surface | not applicable | JVM reflection and a Kotlin source fence over the builder's collaborators, not behavior. What it fenced is a signature fact here: the absence pass reads evidence only through the concrete `IndexSourceReader` (`Captured::scan`), binding takes only `&BindingWitness`, and every inferred mint takes `&PassStamps`, which only the pass constructs (probes in `crates/plainbase-domain/tests/capabilities.rs`). Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | identity helper direct surface | not applicable | JVM reflection and a Kotlin source fence over the builder's collaborators, not behavior. What it fenced is a signature fact here: the absence pass reads evidence only through the concrete `IndexSourceReader` (`Captured::scan`), binding takes only `&BindingWitness`, and every inferred mint takes `&PassStamps`, which only the pass constructs (probes in `crates/plainbase-domain/tests/capabilities.rs`). Also a row in `model.md`, `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | snapshot assembler direct surface | not applicable | JVM reflection and a Kotlin source fence over the builder's collaborators, not behavior. What it fenced is a signature fact here: the absence pass reads evidence only through the concrete `IndexSourceReader` (`Captured::scan`), binding takes only `&BindingWitness`, and every inferred mint takes `&PassStamps`, which only the pass constructs (probes in `crates/plainbase-domain/tests/capabilities.rs`). Also a row in `model.md`, `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | passive schema | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `model.md`, `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | passive deferred surface | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | dependency public authority exposure | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `model.md`, `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | assembler materialized result graph | not applicable | JVM reflection and a Kotlin source fence over the builder's collaborators, not behavior. What it fenced is a signature fact here: the absence pass reads evidence only through the concrete `IndexSourceReader` (`Captured::scan`), binding takes only `&BindingWitness`, and every inferred mint takes `&PassStamps`, which only the pass constructs (probes in `crates/plainbase-domain/tests/capabilities.rs`). Also a row in `model.md`, `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | same-spelled member shadows imported constructor in value resolution | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | same-spelled callback and local declarations retain their legal scopes | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | same-spelled member leaves the reached public graph clean | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | indexing passive confinement | not applicable | JVM reflection and a Kotlin source fence over the builder's collaborators, not behavior. What it fenced is a signature fact here: the absence pass reads evidence only through the concrete `IndexSourceReader` (`Captured::scan`), binding takes only `&BindingWitness`, and every inferred mint takes `&PassStamps`, which only the pass constructs (probes in `crates/plainbase-domain/tests/capabilities.rs`). Also a row in `service.md` |
| domain/service/IndexCollaboratorAuthorityTest.kt | loadability and source ownership cross-check | not applicable | a Kotlin source-tree or JVM reflection fence, not behavior. Also a row in `service.md` |
| domain/root/AbsenceProofSurvivesTest.kt | accepted rejects an inferred proof source | not applicable | compiler-enforced (D10 section 4, AbsenceProofSurvivesTest.kt:26): `AbsenceProof::accepted` takes `AcceptedSource`, which has only `ApiDelete` and `Operator`, so an EPOCH source cannot be passed. The Kotlin check (AbsenceProof.kt:184) has no run-time counterpart left to test. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | accepted rejects empty covers | root/absence_proof.rs `accepted_rejects_empty_covers` | ported; same inputs (OPERATOR, `ObservationId(1)`, `BindingEpoch(0)`, empty covers). Kotlin asserts only the exception type; the Rust test also pins the Kotlin `require` message. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | inferred rejects an accepted proof source | not applicable | compiler-enforced by the mint signatures (AbsenceProofSurvivesTest.kt:50): Kotlin's one `inferred` factory took any `ProofSource`; here each inferred source has its own mint, `AbsenceProof::epoch`, `AbsenceProof::object_list` and `AbsenceProof::git`, and none takes a `ProofSource` parameter (each sets EPOCH, OBJECT_LIST or GIT itself). `accepted` takes `AcceptedSource`, and the only constructor that takes any `ProofSource`, `AbsenceProof::new`, is private to absence_proof.rs. The Kotlin check (AbsenceProof.kt:197) has no run-time counterpart left to test. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | inferred rejects empty covers | root/absence_proof.rs `inferred_rejects_empty_covers` | ported, with the same stamps (`ObservationId(1)`, `BindingEpoch(0)`) and empty covers. Kotlin mints EPOCH; the Rust EPOCH mint takes an `EpochConfirmation`, which cannot be empty (observation_epoch.rs `EpochConfirmation::new`), so the test asks the two mints that take covers, `object_list` and `git`, and asserts `Err(EmptyCovers)` from each. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | an INFERRED proof for root A is refuted by A's own witness of the id - survives is null | root/absence_proof.rs `an_inferred_proof_for_root_a_is_refuted_by_as_own_witness_of_the_id_survives_is_null` | ported; the inferred EPOCH proof is built with the module-private constructor: the EPOCH mint needs an `EpochConfirmation`, which only `ObservationEpoch` builds. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | per-root: the SAME id witnessed under root B does NOT refute an inferred absence claimed in root A | root/absence_proof.rs `per_root_the_same_id_witnessed_under_root_b_does_not_refute_an_inferred_absence_claimed_in_root_a` | ported, inferred proof as above. Watched red: a bare-id witness (`witnessed.iter().any(. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | partial: only the witnessed id is removed; the rest of the proof survives | root/absence_proof.rs `partial_only_the_witnessed_id_is_removed_the_rest_of_the_proof_survives` | ported, inferred proof as above. `shouldContainExactlyInAnyOrder listOf(y)` over one element is an exact comparison with `[y]`. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | a NON-inferred proof (OPERATOR) survives whole even when its own root witnesses the id - caused, not inferred | root/absence_proof.rs `a_non_inferred_proof_operator_survives_whole_even_when_its_own_root_witnesses_the_id_caused_not_inferred` | ported; built through `AbsenceProof::accepted` with `AcceptedSource::Operator`. The same row is in `root.md`, which this unit updated |
| domain/root/AbsenceProofSurvivesTest.kt | an empty witness never refutes anything, whatever the source | root/absence_proof.rs `an_empty_witness_never_refutes_anything_whatever_the_source` | ported, inferred proof as above. The same row is in `root.md`, which this unit updated |
| domain/root/InferredMintTripwireTest.kt | the marker token occurs exactly four times in the two authority files | not applicable | D10 section 4, tripwire check 1: there is no opt-in marker to count. Who may mint is a signature fact: `AbsenceProof`'s fields are private, the only constructor that takes any `ProofSource` (`AbsenceProof::new`) is private to absence_proof.rs, and the three inferred mints (`epoch`, `object_list`, `git`) each require a `&PassStamps`, which only the absence pass constructs (`service/index_builder/absence_pass.rs`, `Captured::capture`). The compile_fail probes in `crates/plainbase-domain/tests/capabilities.rs` watch the compiler refuse a `PassStamps` built (E0451) or defaulted (E0599) outside the pass, a `BindingWitness` built outside it (E0423), a plain witness map handed to binding (E0308) and a late token handed to the GIT mint (E0061). Each of the five was watched red under both feature sets (with and without `test-mint`), by making its target compile (public fields, a `Default` derive, the old map parameter, an extra `ObservationId` on `git`), and then restored. The same row is in `root.md`, which this unit updated |
| domain/root/InferredMintTripwireTest.kt | no Gradle compiler option grants the inferred mint marker | `release_graph::release_graph_excludes_test_mint`, `release_graph::no_compiler_option_grants_test_mint` | Ported. The graph test checks normal/build feature resolution for the CLI package (default and `--all-features`) and the default workspace. The compiler-option test checks Cargo config files and workspace crates' `build.rs` files for `test-mint`. See `root.md` for the scope and limits. |
| domain/root/InferredMintTripwireTest.kt | the inferred factory directly declares the marker | not applicable | D10 section 4, tripwire check 3: Rust has no marker to place on a factory. The restriction the marker carried is the `&PassStamps` parameter every inferred mint takes (`AbsenceProof::epoch`, `object_list`, `git`), which only the absence pass can supply. The same row is in `root.md`, which this unit updated |
| domain/root/InferredMintTripwireTest.kt | the marker annotation declaration exists | not applicable | D10 section 4, tripwire check 4: Rust has no opt-in annotation to declare; a comment in root/absence_proof.rs records the marker's message and points at D10. The same row is in `root.md`, which this unit updated |
| domain/root/InferredMintTripwireTest.kt | the pass and Git projection field lists match the reviewed token-free surface | not applicable | the owner ruled the field golden dropped (execution plan section 7, D10 defaults; D10 section 4, tripwire check 5). The stamps the golden guarded now live in `PassStamps`, whose fields are private and whose only constructor runs in `Captured::capture`; the GIT, EPOCH and OBJECT_LIST mints take no stamp parameter the pass could fill late (probe `git_mint_observation_id`, E0061). The same row is in `root.md`, which this unit updated |
| domain/root/InferredMintTripwireTest.kt | the sole production opt-in sits directly on AbsencePass | not applicable | D10 section 4, tripwire check 6: no opt-in exists to place. The production minter is the absence pass, the only code that holds a `PassStamps` (its constructor is private to `service/index_builder/absence_pass.rs`); probes `pass_stamps_literal` (E0451) and `pass_stamps_default` (E0599) watch the compiler refuse one built or defaulted anywhere else. A `pub(crate)` widening of that constructor would be invisible to the probes, which compile as separate crates, so it stays a review item. The same row is in `root.md`, which this unit updated |
| domain/root/InferredMintTripwireTest.kt | production sources contain no opt-in diagnostic suppression literal | not applicable | the Rust spelling of the suppression this test fenced is `#[allow(unsafe_code)]`, which would let code `transmute` a forged `AbsenceProof` past its private fields. `plainbase-domain/src/lib.rs` sets `#![forbid(unsafe_code)]` (D10 section 2), and a local `allow` under `forbid` is a compile error (E0453), so the compiler enforces it. The same row is in `root.md`, which this unit updated |

The `root.md` rows for the two root test files above were updated by this unit:

- `AbsenceProofSurvivesTest.kt`: "inferred rejects an accepted proof source" is now not applicable (each inferred mint
  fixes its source by signature); "inferred rejects empty covers" is ported as
  `absence_proof::tests::inferred_rejects_empty_covers`; the "built with the module-private constructor" reasons no
  longer say the mint is missing.
- `InferredMintTripwireTest.kt`: checks 1, 3, 5 and 6 cite the `PassStamps` signatures and the probes. Check 2 is
  ported as `release_graph_excludes_test_mint` and `no_compiler_option_grants_test_mint`.

Every other ledger's deferred row that named `IndexBuilder` as a blocker (177 rows in `model.md`, `page.md`,
`repository.md`, `root.md` and this file) now says the builder is ported and names the harness its test runs on,
found from that Kotlin test file's own text.

Left out, read and judged to need no row here:

- Store and wiring tests that mint inferred proofs directly or build a builder only as a fixture for another subject:
  `BindRevokesProofNativeTest`, `TransactionLogEmissionNativeTest`, `DeferredProofLogEmissionTest`,
  `RetirementCrossRootIsolationTest`, `WriteLockHoldProbeTest`, `SearchRetirementWiringNativeTest`, the object-store
  and the other Ktor tests. Their subjects (the SQLDelight retirement store, search, routes) have rows in their own units; when
  they port, they mint through `PassStamps::for_tests` with the `test-mint` feature.
- `IndexIdentityAssignmentsTest`, `IndexSnapshotAssemblerTest`, `IndexSourceReaderIssueBufferingTest` and
  `RequireDistinctIdsTest` drive `builder.rebuild()`; their rows are under "Round 6 U3" (now pointing at T1).
- The absence pass's remaining obligations that are not this unit's to test: E1 (OPERATOR captures before it reads)
  stays a test in `plainbase-cli`; I4 is `root_availability.rs`
  `the_first_cause_wins_and_a_mark_never_flips_back`; I7 (an absence never clears a `dirty_page` row) belongs to the
  write pipeline (U9); the harness matrix and back-outs 1, 2 and 4 live in the store's apply transaction and wait for
  T1 (the `AbsenceInterleavingHarnessTest` rows above).
- The probes see only `pub` items: a `pub(crate)` widening of `PassStamps`' fields or of the stage types would not turn
  them red, so that stays a review item.

Rust-only tests in this unit (no Kotlin counterpart), each for a stage order, a D3 site, an `Err` path or a rule read
from the Kotlin source:

- `index_builder::tests::freshness_is_captured_before_any_evidence_is_read`: I1, the capture order (IndexBuilder.kt:174-186,
  :489-496)
- `index_builder::tests::a_git_proof_carries_the_stamps_captured_before_the_scan_not_the_ones_landing_during_it`: I1 as a
  property: a revoke and a rebind landing during the scan leave the GIT proof and advance on the pre-scan stamps
- `index_builder::tests::proofs_are_applied_before_identity_binding`: I2 (:206 before :233)
- `index_builder::tests::the_full_witness_feeds_the_apply_and_the_filtered_witness_feeds_binding_and_limbo`: I3
- `index_builder::tests::one_epoch_fold_per_root_per_pass`: I6
- `index_builder::tests::the_latch_is_asked_what_it_protects_only_after_proven`: E2 as call order (a consistent latch
  yields the same suspects either way). Seen red when `protects` was asked before the mint
- `index_builder::tests::the_git_bracket_reads_the_pre_head_at_capture_and_the_post_head_after_the_scan`: E3
- `index_builder::tests::the_apply_reads_availability_live`: the live `unavailable_now` read (:211)
- `index_builder::tests::a_hidden_deleted_path_withholds_the_git_advance`: :461-464, :570-577
- `index_builder::tests::a_listener_reads_current_while_it_runs_and_sees_the_snapshot_it_was_handed`: the lock
  discipline. Seen red (a timeout, not a hang) when the holder's write guard was held through `notify_published`
- `index_builder::tests::a_failing_or_panicking_listener_is_contained_and_the_later_listeners_run`: the D3 containment
  site :663-673
- `index_builder::tests::reindex_replaces_one_page_shares_the_rest_and_notifies_after_the_store`: :606-656 and the page
  listener site :676-685
- `index_builder::tests::reindex_refuses_with_the_kotlin_messages`: :609-621, each an `Err`
- `index_builder::tests::a_search_rebuild_without_an_indexer_is_refused`: :589
- `index_builder::tests::the_first_pass_reads_the_checkpoint_and_later_passes_the_previous_snapshot`: hazard 13 at :168
- `index_builder::tests::a_root_that_scans_to_zero_pages_with_durable_rows_is_a_broken_view_unless_its_corpus_was_seen`:
  :538-566
- `index_builder::tests::only_an_eligible_create_target_asks_for_the_unchanged_binding_confirmation`: :232, :254-265
- `index_builder::tests::the_duplicate_message_lists_each_duplicated_root_once_in_first_occurrence_order`: :115-117
- `index_builder::tests::sources_scan_and_publish_in_registry_rank_order`: hazard 2 at :125
- `index_builder::tests::a_rebuild_calls_last_commits_exactly_once_regardless_of_page_count_never_log_per_page` and
  `a_reindex_does_one_bounded_log_lookup_never_an_unbounded_last_commits_scan`: IndexBuilderHistoryBatchTest's
  assertions over fakes
- `index_builder::tests::issue_summaries_carry_the_kotlin_text`: :794-804
- `index_builder::tests::the_builder_is_shared_across_threads`
- `absence_proof::tests::each_inferred_mint_fixes_its_source_and_takes_its_stamps_from_the_pass`
- `absence_proof::tests::a_mint_for_a_root_the_pass_did_not_stamp_is_a_broken_pass`: Kotlin's `getValue` message
- `observation_epoch::tests::the_epoch_mint_takes_the_confirmations_token_and_the_passs_binding_epoch`
- `index_builder::tests::an_object_list_proof_carries_the_token_captured_before_the_scan_not_one_revoked_during_it`: the
  OBJECT_LIST token (:377). Seen red (`ObservationId(2)` for 1) when the mint read the token live
- `index_builder::tests::an_epoch_proof_carries_the_binding_epoch_captured_before_the_scan_not_one_advanced_during_it`: the
  EPOCH binding epoch (:352). Seen red (`BindingEpoch(5)` for 4) when the mint read the binding epoch live
- `tests/capabilities.rs` `the_capabilities_cannot_be_forged` originally held five absence compile-fail probes,
  `pass_stamps_literal` (E0451), `pass_stamps_default` (E0599), `binding_witness_literal` (E0423),
  `resolve_identities_map` (E0308) and `git_mint_observation_id` (E0061). All five were watched red under both feature
  sets (with and without `test-mint`) by making each target compile (public `PassStamps` fields; a `Default` derive on
  `PassStamps`; public `BindingWitness` fields; `resolve_identities` taking the plain map again; `git` taking an extra
  `ObservationId`), then restored. Each `.stderr` was checked for its code after generation. Three snapshots are the
  same with and without `test-mint`; `pass_stamps_default` and `binding_witness_literal` keep one snapshot per feature
  set (`compile_fail/without_test_mint/`, `compile_fail/with_test_mint/`), because rustc's note names `for_tests` when
  the feature compiles it in. The suite now also holds the grant probes listed in `principal.md`.

After the D10 review panel, the stages were narrowed so the guarantees above hold in the types:

- `Scanned` and `Applied` hold no `Captured`, no `ObservationEpoch`, no whole repository, id map or latch, and no
  content store. They hold narrow views (the inner module `views` in `absence_pass.rs`): the durable rows read, the
  latch's `proven` and `protects`, the checkpoint head read and the proof apply, and each Git root's three reads. So a
  second fold, an `establish` and a token read are not callable after the scan (checked by compiling each: E0609,
  E0609, E0599; reaching through a view's private field is E0616).
- `confirm_epochs` takes the epoch view by value, so the scan folds once (a second call is E0382). Inside `capture`,
  which holds the whole epoch and repository for its four steps, a fold or a second capture would still compile: a
  review-only residue.
- `BindingWitness<'a>` carries the pass's lifetime, so a witness cannot outlive the rebuild that made it (keeping one
  in a `'static` slot is E0597 and E0521).
- The GIT range takes a `StableHead`, which only `GitReads::bracket` builds after reading the post-head itself, never a
  caller's string

Scope of these guarantees (coordinator decision after the panel's re-check). They hold against code outside
`absence_pass.rs`, and for the witness, outside one `rebuild_internal` call. Module privacy is the boundary, so code
written inside it can still misuse it, and these three routes compile (each shown by the re-check):
- **Witness reuse within one rebuild scope.** Inside the builder module, two captures in one `rebuild_internal` can
  hand the first pass's `BindingWitness` to `resolve_identities` with fresh scans, before the second pass applies.
- **A second fold during the scan.** `Epochs::scanned` takes `&self`, so `absence_pass.rs` can call it twice while
  scanning.
- **A replaced pre-head.** `GitReads::bracket` takes the pre-head map as an argument, so `absence_pass.rs` can pass a
  late HEAD, or pair one root's `StableHead` with another root's reads.

None of these is on the production call path; the re-check found no behavior change. They are review items for any
edit to those two files, as `pub(crate)` widening already is.

## Round 6 U9

This unit adds `WritePipeline`, `WritePipelinePorts`, `RootStoreLookup`, `WriteIntent`, `CreateIntent` and the
`WriteHistoryHook` trait with `<dyn WriteHistoryHook>::commit_unattributed` (Kotlin's no-arg `commit` extension), in
`service/write_pipeline.rs`.

Found by `rg` over both test trees for `WritePipeline`, `writePipeline(`, `reconcileDirtyPages`, `WriteIntent(`,
`CreateIntent(` and `WriteHistoryHook`, then by file name for every `WritePipeline*Test`. Each hit was read for whether
its assertion is on this unit's output. Every pipeline test runs on IndexHarness, `SearchRetirementWorld` or a graph of
real adapters of its own (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which wait for the
testkit unit (T1); a REST harness waits for T3. No Kotlin test needs only ported code, so none is ported. Where the
behavior can be driven over in-crate fakes (an in-memory tree with a real compare-and-swap and exclusive create, an
in-memory journal, and a real `IndexBuilder` over them), a Rust-only test pins it and the row names it.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/WritePipelineTest.kt | an external on-disk edit before reindex is never clobbered (disk-authoritative) | deferred | needs IndexHarness (T1): the detection is `LocalContentStore`'s compare-and-swap over a file edited on disk. The pipeline's half (a mismatch writes nothing and reports `content_changed`) is pinned by the Rust-only `write_pipeline::tests::a_stale_base_restores_the_prior_row_and_reports_the_current_bytes` |
| domain/service/WritePipelineTest.kt | a matching base_hash writes bytes verbatim and reflects in the snapshot | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::a_save_writes_its_bytes_reindexes_the_page_and_clears_its_write_ahead_mark` (bytes on disk, the reindexed hash, the mark cleared) |
| domain/service/WritePipelineTest.kt | a slug change is rejected; a redirect_from change is rejected; an id change is rejected | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::a_rename_is_refused_before_anything_is_journaled_or_written` |
| domain/service/WritePipelineTest.kt | removing a materialized id is rejected; changing it is rejected; the file is untouched | deferred | needs IndexHarness (T1). The removed-id and changed-id refusals, with the file untouched, are pinned by the Rust-only `write_pipeline::tests::a_rename_is_refused_before_anything_is_journaled_or_written` |
| domain/service/WritePipelineTest.kt | a body-only edit to a page whose on-disk id differs from its assigned pageId is allowed | deferred | needs IndexHarness (T1): the duplicate page whose assigned id differs from its on-disk id comes from the real identity pass over two files |
| domain/service/WritePipelineTest.kt | an unreadable on-disk file yields a typed Unreadable, not a throw | deferred | needs IndexHarness (T1) and `LocalContentStore`'s permission handling. The pipeline's half (a clean Unreadable restores the row and reports the cause) is pinned by the Rust-only `write_pipeline::tests::a_mutated_unreadable_keeps_the_write_ahead_mark_and_a_clean_one_restores` |
| domain/service/WritePipelineTest.kt | a mutated-target Unreadable retains the dirty mark; reconcile drift-skips a partial and clears a fully-landed copy | deferred | needs IndexHarness (T1). Pinned in part by the Rust-only `write_pipeline::tests::a_mutated_unreadable_keeps_the_write_ahead_mark_and_a_clean_one_restores` and `reconcile_recovers_a_matching_page_and_leaves_a_drifted_one_marked` |
| domain/service/WritePipelineTest.kt | a mutated-target create Unreadable retains the dirty mark; a nothing-landed one clears it | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::a_create_that_writes_nothing_clears_its_mark_and_a_mutated_unreadable_keeps_it` |
| domain/service/WritePipelineTest.kt | a create whose search sync fails is WrittenButUnindexed; the dirty row is retained and reconcile recovers it | deferred | needs IndexHarness (T1) with a failing `SearchProvider` behind `SearchIndexer::sync_page`. The containment itself (a post-create `Err` is WrittenButUnindexed with its own text, the mark kept) is pinned by the Rust-only `write_pipeline::tests::a_failed_post_create_step_is_written_but_unindexed_with_its_message_and_keeps_the_mark`. Also a row under SectionSplitter and SearchIndexer |
| domain/service/WritePipelineTest.kt | create threads author/committer through to the history hook | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::a_create_binds_indexes_threads_its_attribution_and_clears_its_mark` |
| domain/service/WritePipelineTest.kt | only an eligible CREATE uses unchanged confirmation; ordinary rebuild stays on bind path | deferred | needs IndexHarness (T1) and its recording id map. The builder's half is `index_builder::tests::only_an_eligible_create_target_asks_for_the_unchanged_binding_confirmation` |
| domain/service/WritePipelineTest.kt | a CREATE confirmation failure retains bytes, dirty recovery, and the old published snapshot | deferred | needs IndexHarness (T1) and its failing confirmation id map |
| domain/service/WritePipelineTest.kt | a declined CREATE confirmation falls back to the original ordered binds | deferred | needs IndexHarness (T1) and its recording id map |
| domain/service/WritePipelineTest.kt | CREATE confirmation requires one exact registered local root | deferred | needs IndexHarness (T1) |
| domain/service/WritePipelineTest.kt | CREATE confirmation rejects incomplete, buffered, and unavailable evidence | deferred | needs IndexHarness (T1). Also a row under CanonicalUrlBuilder |
| domain/service/WritePipelineTest.kt | CREATE confirmation rejects absent, wrong-root, unmaterialized, and conflicted assignments | deferred | needs IndexHarness (T1) |
| domain/service/WritePipelineReconcileTest.kt | a post-write failure yields WrittenButUnindexed, with the bytes on disk and a write-ahead mark | deferred | needs IndexHarness (T1). The same throwing commit hook over fakes is the Rust-only `write_pipeline::tests::a_failed_post_write_step_is_written_but_unindexed_with_its_message_and_keeps_the_mark` (the D3 save site, WritePipeline.kt:497-516) |
| domain/service/WritePipelineReconcileTest.kt | a no-write conflict after a prior WrittenButUnindexed restores the prior dirty row intact | deferred | needs IndexHarness (T1). The restore is pinned over fakes by the Rust-only `write_pipeline::tests::a_stale_base_restores_the_prior_row_and_reports_the_current_bytes` |
| domain/service/WritePipelineReconcileTest.kt | reconcile drift-skips a marked page whose on-disk bytes never matched the recorded hash | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::reconcile_recovers_a_matching_page_and_leaves_a_drifted_one_marked` |
| domain/service/WritePipelineReconcileTest.kt | reconcile skips a dirty row whose root differs from the pipeline's, leaving it marked | deferred | needs IndexHarness (T1). IndexHarness's policies cover only `docs` (IndexHarness.kt:78-79), so the `extra` row is kept by the policy arm (WritePipeline.kt:403-409, `allowsFile` is false for a root with no policy), not the no-store arm. That arm is pinned over fakes by the Rust-only `write_pipeline::tests::a_hidden_recovery_row_is_neither_read_nor_recommitted`, and the fail-closed lookup for an unlisted root by `content_path_policy::tests::map_lookups_fail_closed_for_an_unregistered_root`; `the_status_arms_keep_their_rows_without_reading_them` gives `extra` a policy so its row reaches the no-store arm instead |
| domain/service/WritePipelineReconcileTest.kt | reconcile reindexes a matching-hash page and clears it, leaving a drifted page marked | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::reconcile_recovers_a_matching_page_and_leaves_a_drifted_one_marked` |
| domain/service/WritePipelineReconcileTest.kt | reconcile keeps the recovery row when the root disappears under its classified read | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::an_absence_never_clears_a_dirty_page_row` (its `RootDown` half) |
| domain/service/WritePipelineReconcileTest.kt | reconcile keeps the recovery row when a post-read recovery step fails | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::one_failed_page_keeps_its_row_and_never_stops_the_reconcile` (the D3 reconcile site, WritePipeline.kt:391-397) |
| domain/service/WritePipelineReconcileTest.kt | reconcile leaves a newly hidden recovery row untouched | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::a_hidden_recovery_row_is_neither_read_nor_recommitted` |
| domain/service/WritePipelineConcurrencyTest.kt | concurrent saves to two different pages both succeed and write verbatim | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::concurrent_saves_to_two_pages_both_land` |
| domain/service/WritePipelineConcurrencyTest.kt | two threads racing the same page with the same stale base_hash leave exactly one winner | deferred | needs IndexHarness (T1) |
| domain/service/WritePipelineLockOrderingTest.kt | a watcher rebuild racing a save cannot deadlock, and the save re-syncs search | deferred | needs IndexHarness (T1) with a search indexer. The lock order it guards is traced on `WritePipeline` (the hazard 12 comment). Also a row under SectionSplitter and SearchIndexer |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | a watcher rebuild racing a create publishes a stale-but-consistent view; the create's rebuild converges | deferred | needs IndexHarness (T1) |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE rebuild repairs an incoming broken link and fires its coordination scan | deferred | needs IndexHarness (T1) and the renderer. Also a row under LinkChecker |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE confirms bindings after an external content change | deferred | needs IndexHarness (T1) |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE falls back to ordered binds after an external ID change | deferred | needs IndexHarness (T1) |
| domain/service/WritePipelineCrossRootReindexTest.kt | a second root starting to hold the id mid-save must NOT send the reindex at the other root's file | deferred | needs the multi-root IndexHarness (T1). Also a row under SectionSplitter and SearchIndexer |
| domain/service/WritePipelineCrossRootReindexTest.kt | a second root starting to hold the id mid-save must NOT let a rename slip past the edit-classification guard | deferred | needs the multi-root IndexHarness (T1). Also a row under SectionSplitter and SearchIndexer |
| nativeTest/domain/service/WritePipelineNativeTest.kt | a matching-hash save writes bytes verbatim and reports Written | deferred | needs its own graph of real adapters in the native image (`LocalContentStore`, `FlexmarkRenderer`, `FrontmatterReader`, the SQLDelight repositories), which the testkit provides (T1) |
| frameworks/git/WritePipelineGitConcurrencyTest.kt | two pages saved through the monitor both commit, no index.lock, two one-file commits | deferred | needs IndexHarness (T1) and the git adapter (`plainbase-git`) behind its commit hook |
| frameworks/git/DiscussionWriterGitTest.kt | a page save cannot land inside a discussion commit | deferred | needs its `GitWriterHarness` over IndexHarness and the git adapter (T1, `plainbase-git`); the pipeline is ported. Its observation of the saver BLOCKED on the monitor is noted under Round 6 U7 |
| frameworks/git/DiscussionWriterGitTest.kt | concurrent page saves and discussion comments all commit | deferred | needs its `GitWriterHarness` over IndexHarness and the git adapter (T1, `plainbase-git`); the pipeline is ported |
| domain/service/AbsenceClassifierTest.kt | reconcile KEEPS an interrupted save's recovery row on an unverified absence - it is USER CONTENT | deferred | needs IndexHarness (T1). Pinned over fakes by the Rust-only `write_pipeline::tests::an_absence_never_clears_a_dirty_page_row` (invariant I7). Also a row under Round 6 U1a |
| domain/service/IndexBuilderHistoryCoherenceTest.kt | after a save the published page snapshot's commit matches its content_hash epoch | deferred | needs IndexHarness (T1) with a git history provider. Also a row under Round 6 U8 and in `model.md` |
| domain/service/SearchRetirementTargetedTest.kt | a stale authorized edit remains dirty until same-path reclaim, then reconciles | deferred | needs `SearchRetirementWorld` (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories, `Fts5SearchProvider`), which the testkit provides (T1). Also a row under SectionSplitter and SearchIndexer and in `model.md` |
| domain/service/SearchRetirementTargetedTest.kt | a live targeted write surfaces a point-authority failure and recovers without a whole read | deferred | needs `SearchRetirementWorld` (T1), as above. Also a row in `model.md` |
| domain/service/SearchRetirementTargetedTest.kt | a proof from the post-CAS hook clears the dirty row and targeted refusal does not recreate it | deferred | needs `SearchRetirementWorld` (T1), as above, and its SQLDelight retirement store, whose proof apply clears the row. Also a row in `model.md` |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | same-path create waits behind a gated old explicit swap and then indexes successfully | deferred | needs `SearchRetirementWorld` (T1) and gated threads. Also a row under SectionSplitter and SearchIndexer and in `model.md` |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | a creator reclaim before whole-set capture leaves the retained old row until creator publication | deferred | needs `SearchRetirementWorld` (T1). Also a row in `model.md` |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | a post-capture creator fails both index attempts and dirty reconciliation restores the reclaimed page | deferred | needs `SearchRetirementWorld` (T1). Also a row in `model.md` |
| domain/service/WritePathCorpusPerfTest.kt | write-path ceilings: create/solo-save/blocked-save at 1,000 pages + the 250-page slope (recorded, tripwired) | deferred | a performance gate; needs IndexHarness (T1) over a generated corpus. Also a row in `model.md` |
| domain/service/WritePathCorpusPerfTest.kt | serve-shape create: full passes at the scan chokepoint - binding LOCAL observation, never a CI gate | deferred | a performance observation; needs IndexHarness (T1). Also a row in `model.md` |
| domain/service/MultiRootCorpusPerfTest.kt | 1,000 pages in 1 root vs 3: rebuild / create / render (ratios recorded, the 1-root literals gated) | deferred | a performance gate; needs IndexHarness (T1). Also a row under Round 6 U8 and in `model.md` |
| frameworks/koin/IndexModuleWiringTest.kt | the serving projection keeps the observed graph shared and defers request-time root status | deferred | needs the composition root (`plainbase-cli`): the shared monitor is `Arc::ptr_eq` on `WritePipelinePorts::monitor` and `DiscussionWriterPorts::monitor`. Also a row under Round 6 U7 |
| frameworks/ktor/MultiRootRuntimeTest.kt | a CREATE into a vanished root is 503 root_unavailable - NOT content_unreadable, and the dir is not recreated | deferred | asserts the journal is empty after the store's root-loss throw (:670), the create's catch-by-type clear and rethrow (WritePipeline.kt:200-208). Needs the multi-root REST harness (T3) over `LocalContentStore`. Pinned over fakes by the Rust-only `write_pipeline::tests::a_root_loss_from_the_create_clears_the_mark_and_fails` |
| frameworks/ktor/MultiRootRuntimeTest.kt | an EDIT into a vanished root is 503 root_unavailable - NEVER 409 page_deleted - and the journal is untouched | deferred | asserts the journal holds exactly the prior row after the CAS's root-loss throw (:705), the restore-then-rethrow arm (WritePipeline.kt:106-115). Needs the multi-root REST harness (T3) over `LocalContentStore`. Pinned over fakes by the Rust-only `write_pipeline::tests::a_root_loss_from_the_compare_and_swap_restores_the_prior_row_and_fails` |
| frameworks/ktor/MultiRootRuntimeTest.kt | a dirty-page journal row under a root that is not serving is SKIPPED, never CLEARED | deferred | calls `reconcileDirtyPages` and asserts the row survives the already-marked status arm (:733, WritePipeline.kt:418-422). Needs `MultiRootRestHarness` (T3). Pinned over fakes by the Rust-only `write_pipeline::tests::the_status_arms_keep_their_rows_without_reading_them` (its `docs` row) |
| frameworks/ktor/MultiRootRuntimeTest.kt | a dirty row whose FILE is gone with NO proof is KEPT - an unproven absence never destroys a recovery record | deferred | calls `reconcileDirtyPages` and asserts the row survives the `AbsenceUnknown` arm (:927, WritePipeline.kt:443-448, invariant I7). Needs `MultiRootRestHarness` (T3) and an epoch break. Pinned over fakes by the Rust-only `write_pipeline::tests::an_absence_never_clears_a_dirty_page_row` |
| frameworks/ktor/WriteRouteCreateTest.kt | a post-write hook failure on create is 201 with warning reindex_deferred; the bytes are on disk | deferred | asserts the dirty row is kept (:254), the create containment's retained write-ahead mark (WritePipeline.kt:262-269), and the 201 the route maps from `WrittenButUnindexed`. Needs the REST harness (T3). The containment is pinned over fakes by the Rust-only `write_pipeline::tests::a_failed_post_create_step_is_written_but_unindexed_with_its_message_and_keeps_the_mark` |
| frameworks/ktor/WriteRouteCreateTest.kt | a create flows through the history hook seam (off-Git no-op AND a recording hook) | deferred | asserts the hook gets the created path and the composed bytes (:237-238), the pipeline's commit call (WritePipeline.kt:239). Needs the REST harness (T3). The root, path, attribution and bytes are pinned over fakes by the Rust-only `write_pipeline::tests::a_create_binds_indexes_threads_its_attribution_and_clears_its_mark`; the hook records the intent buffer and the test asserts `hook.bytes() == [bytes]` |
| frameworks/ktor/WriteRouteCreateTest.kt | the new page is searchable on the first request after the POST (rebuild synced search) | deferred | the hit comes from the create's own rebuild and targeted reindex (WritePipeline.kt:241, :259), whose search sync is what makes the page findable at once (:157). Needs the REST harness (T3) and the search adapter (`Fts5SearchProvider`) |
| frameworks/ktor/WriteRouteCreateTest.kt | two concurrent POSTs of the same folder+slug yield exactly one 201 and one 409 page_exists | deferred | the second create, serialized behind the first on the pipeline monitor, passes the URL guard (same path) and gets `AlreadyExists` with its path (:189-193). Needs the REST harness (T3) and `LocalContentStore`'s exclusive create |
| frameworks/ktor/WriteRouteCreateTest.kt | a create whose URL matches a DANGLING alias (target page absent) is 201, not blocked | deferred | the create's live-alias check (WritePipeline.kt:336-342) ignores an alias whose target is not a page of the root (:868). Needs the REST harness (T3). Pinned over fakes by the Rust-only `write_pipeline::tests::only_a_live_alias_blocks_a_create` (its `stale` alias) |
| frameworks/ktor/WriteRouteTest.kt | a CAS write against a page whose absence is UNVERIFIED is 503 absence_unverified - NEVER page_deleted (A4) | deferred | the 503 is the pipeline's `AbsenceUnverified` for a bound file the CAS cannot find (WritePipeline.kt:128-129). The guarded save path is ported in `guarded_mutating_facade.rs`. Needs the REST harness (T3). Pinned over fakes by the Rust-only `write_pipeline::tests::a_missing_page_is_unverified_while_the_index_binds_it_and_page_deleted_otherwise` |
| frameworks/ktor/WriteRouteTest.kt | a CAS write against a PROVEN absence (its binding retired) is the frozen 409 page_deleted, current_* null | deferred | the 409 is the pipeline's `page_deleted` conflict with null current fields (WritePipeline.kt:130, :557-563). The guarded save path is ported in `guarded_mutating_facade.rs`. Needs the REST harness (T3) and the SQLDelight retirement store. Pinned over fakes by the unbound half of the Rust-only `write_pipeline::tests::a_missing_page_is_unverified_while_the_index_binds_it_and_page_deleted_otherwise` |
| frameworks/ktor/WriteRouteTest.kt | a legal title edit is 200 at the same path; no new file appears | deferred | the 200 is the pipeline's `Written`, and the bytes land at the intent's own pinned path (:415-417). The guarded save path is ported in `guarded_mutating_facade.rs`. Needs the REST harness (T3) and `LocalContentStore`. Pinned over fakes by the Rust-only `write_pipeline::tests::a_save_writes_its_bytes_reindexes_the_page_and_clears_its_write_ahead_mark` |
| frameworks/ktor/WriteRouteTest.kt | a slug change is 422 slug_change_unsupported; a redirect_from change is 422 redirect_from_change_unsupported | deferred | the 422's `field` is the pipeline's `UnsupportedEdit` field (WritePipeline.kt:540-544). Needs the REST harness (T3). Pinned over fakes by the Rust-only `write_pipeline::tests::a_rename_is_refused_before_anything_is_journaled_or_written` |
| frameworks/ktor/ObjectHybridRouteParityTest.kt | edit Deleted: the object is gone at the BUCKET, and an UNPROVEN absence is 503 - the local parity | deferred | the 503 is the pipeline's `AbsenceUnverified` (WritePipeline.kt:128-129) over the hybrid store. Needs unported `ObjectContentStore` CAS and the REST harness (T3). Pinned over fakes by the Rust-only `write_pipeline::tests::a_missing_page_is_unverified_while_the_index_binds_it_and_page_deleted_otherwise` |

Rows elsewhere that named `WritePipeline` as a blocker (76, in `model.md` and this file, two of them through "Same
blockers") now say the pipeline is ported and name the harness their test runs on, found from that Kotlin test file's own
text. The other ledgers mention the pipeline only in survey prose, and `principal.md`'s ChokePointArchitectureTest row
is blocked on the unported route-facing tree, not on the pipeline.

Left out, read and judged to need no row here:

- Route and facade tests (`WriteRouteTest`, `WriteRouteCreateTest`, `WriteGoldenTest`, `AgentDirectCommitAuthzRouteTest`,
  `ProposalApplyAuthzRouteTest`, `ProposalApplyRootPinTest`, `ProposalContentPolicyTest`, `CreateApplyDifferentialTest`,
  `ObjectHybridRouteParityTest`, `AssetUploadNoHistoryTest`, `MultiRootRuntimeTest`, `FacadeGuardTest`,
  `GuardedApplicationFactoryTest`, `native:WriteRouteCreateNativeTest`): their subject is the routes and
  `GuardedMutatingFacade` (round 7) on the REST harness (T3). Those whose assertion turns on a pipeline outcome have rows:
  under CanonicalUrlBuilder, UrlAliasRegistry, the D3 types and this file's earlier sections, now naming the REST harness
  as the blocker, and in the table above for the journal, containment, absence, rename-guard, live-alias and hook
  assertions and the success paths. The rest assert the route's own validation or composition, the read route, or a store
  answer (`Exists`, `Rejected`, `Unreadable`) that the pipeline passes through as the matching outcome, which the Rust-only
  `a_create_that_writes_nothing_clears_its_mark_and_a_mutated_unreadable_keeps_it` and
  `a_mutated_unreadable_keeps_the_write_ahead_mark_and_a_clean_one_restores` pin over fakes.
- `LostDataDirRecoveryTest`: calls `reconcileDirtyPages` on an empty journal while it asserts boot recovery
  (`plainbase-cli`); `HistoryModuleRootModeTest` and `ContentModuleWiringTest`: the composition root's commit hook
  adapter, which dispatches over the per-root history providers (`plainbase-cli`).
- `CommandOutputTest`: its `WriteIntent` is the CLI's own type (`frameworks/cli/CommandOutput.kt:32`), not this one.
- `ObjectBootOrderTest`, `ObjectContentStoreQ8Test`, `LocalContentStoreCasTest`: name the pipeline in comments only; their
  subject is the stores.
- Source and reflection fences: `ChokePointArchitectureTest` and `GrantUnforgeabilityTest` (rows under Round 6 U1a and in
  `principal.md`; the grants are `pub fn new(&GrantMint, ..)`), `RuntimeCompositionArchitectureTest` (the composition
  root) and `IndexCollaboratorAuthorityTest` (rows under Round 6 U8).

Rust-only tests in this unit (no Kotlin counterpart over these inputs), each for a D3 site, an `Err` path, invariant I7
or a rule read from the Kotlin source:

- `write_pipeline::tests::an_absence_never_clears_a_dirty_page_row`: invariant I7 (D10), WritePipeline.kt:434-448.
  Seen red when the absence arm cleared the row
- `write_pipeline::tests::a_failed_post_write_step_is_written_but_unindexed_with_its_message_and_keeps_the_mark`,
  `a_reindex_refusal_reaches_the_outcome_as_its_own_message`, `a_panicking_post_write_step_is_contained_keeps_the_mark_and_frees_the_monitor`,
  `a_panic_without_text_is_stored_as_unknown`, `a_post_write_failure_on_a_vanished_root_marks_it_before_answering` and
  `a_failing_root_probe_replaces_the_outcome_with_its_failure`: the D3 save site :497-516 (rule 8, hazard 13 at :515)
- `write_pipeline::tests::a_failed_post_create_step_is_written_but_unindexed_with_its_message_and_keeps_the_mark`,
  `a_create_into_a_root_that_died_mid_request_never_answers_success` and
  `a_panicking_post_create_step_is_contained_and_keeps_the_mark`: the D3 create site :234-269 (the belt at :248)
- `write_pipeline::tests::one_failed_page_keeps_its_row_and_never_stops_the_reconcile` and
  `a_failing_root_probe_ends_the_reconcile_with_its_failure`: the D3 reconcile site :391-397. The three panic tests above
  and `one_failed_page_keeps_its_row_and_never_stops_the_reconcile` were seen red with the `catch_unwind` in `contained`
  removed
- `write_pipeline::tests::a_root_loss_from_the_compare_and_swap_restores_the_prior_row_and_fails`,
  `an_io_failure_from_the_compare_and_swap_passes_uncaught_and_keeps_the_write_ahead_mark`,
  `a_root_loss_from_the_create_clears_the_mark_and_fails`: the catch-by-type arms :106-115 and :200-208
- `write_pipeline::tests::a_missing_page_is_unverified_while_the_index_binds_it_and_page_deleted_otherwise`: :119-131
- `write_pipeline::tests::a_write_to_a_root_without_a_store_fails_and_leaves_its_mark`: :105 with an unregistered root
- `write_pipeline::tests::parent_missing_from_a_page_create_is_a_bug`: :228
- `write_pipeline::tests::a_create_whose_url_another_page_owns_is_a_slug_conflict_and_writes_nothing`,
  `a_new_folder_whose_url_an_indexed_folder_owns_is_a_slug_conflict` and `only_a_live_alias_blocks_a_create`: :286-348
- `write_pipeline::tests::the_status_arms_keep_their_rows_without_reading_them` and
  `a_journal_that_cannot_be_read_fails_the_reconcile`: :385, :410-422

Added after validation, one per routing mutation that had stayed green, each seen red under its mutation and restored:

- `write_pipeline::tests::a_save_absorbs_a_root_unavailable_from_the_reindex`: the save site has no rethrow arm, so the
  wildcard absorbs a RootUnavailable from the reindex (:509-516, D3 rule 3). Red when an arm returned `Err` for
  `ServiceError::RootUnavailable` before the wildcard in `commit_and_index`
- `write_pipeline::tests::a_failing_root_probe_replaces_the_create_outcome_with_its_failure`: the create's probe at :266
  replaces the outcome. Red when `self.mark_if_root_gone(&intent.root)?` was deleted from `create_and_index`
- `write_pipeline::tests::an_io_failure_from_the_create_passes_uncaught_and_keeps_the_write_ahead_mark`: the create
  catches only RootUnavailable (:202). Red when the non-Unavailable arm cleared the mark
- `write_pipeline::tests::a_create_carries_its_commit_sha_into_written`: :239 and :261. Red when the create's `Written`
  hard-coded `commit: None`
- `write_pipeline::tests::the_create_marks_the_journal_before_the_exclusive_create_runs`: the write-ahead order at
  :190-201, observed from inside the fake store's `create_exclusive`. Red (the store saw no mark) when the mark moved
  after `create_exclusive`

The hook fake also records the bytes it is handed. `a_save_writes_its_bytes_reindexes_the_page_and_clears_its_write_ahead_mark`,
`a_create_binds_indexes_threads_its_attribution_and_clears_its_mark` and
`reconcile_recovers_a_matching_page_and_leaves_a_drifted_one_marked` assert the exact bytes: the intent's buffer on save and
create, the bytes read back off disk on reconcile. All three went red when the three hook calls passed empty bytes.

## Round 7 small services and facades

This unit adds `DiscussionFacade` and `DiscussionAnchorRequest` (`discussion_facade.rs`), `ProposalFacade`, `ProposalCommandResource`, `ProposeCommand`, `Edit` and `Create` (`proposal_facade.rs`), `DiscussionPageResolver`, `DiscussionPageResolution` and `Match` (`discussion_page_resolver.rs`), `ProposalAuthorLabeler` (`proposal_author_labeler.rs`), and `PageService`, `PagePayload` and `PageHtmlPayload` (`page_service.rs`).

Found by `rg` over both test trees for `DiscussionFacade`, `DiscussionAnchorRequest`, `ProposalFacade`, `ProposalCommandResource`, `ProposeCommand`, `DiscussionPageResolver`, `DiscussionPageResolution`, `ProposalAuthorLabeler`, `PageService`, `PagePayload` and `PageHtmlPayload`, then by file name. Each hit was read for whether its subject is this unit's code.

Left out, because the test's subject is another unit's code and this unit's types are fixture values or inputs:
- Route, MCP and wiring tests whose subject is an HTTP or MCP surface: `ProposalAuthzRouteTest`, `ProposalApplyAuthzRouteTest`, `ProposalRouteTest`, `ProposalContentPolicyTest`, `AgentDirectCommitAuthzRouteTest`, `DiscussionRoutesTest`, `McpFacadeIdentityTest`, `ServerRunTest`, and the Koin wiring tests `DiscussionModuleTest`, `IndexModuleWiringTest` and `DiscussionConfigWiringTest` (Koin is dropped).
- `ProposalApplyRootPinTest.kt` drives the apply through `IndexHarness` and `SaveRequest`. It imports none of this unit's types.
- Harness and fixture uses of `PageService` (`RestHarness.kt`, `AuthRouteHarness.kt`, `GuardedApplicationFactoryTest.kt`, `IndexBuilderCheckpointTest.kt`, `NativeRestWiring.kt`), of `DiscussionPageResolver` (`DiscussionPageSupplierCacheTest.kt`) and of `ProposalFacade` mocks (`ServerRunTest.kt`). `PageService` has no Kotlin test of its own.
- `IndexCollaboratorAuthorityTest.kt`: its rows are already in the table above (earlier unit), so this unit adds none.
- `frameworks/discussion/DiscussionWireGoldenTest.kt`, five of its eight tests: they build a real `DiscussionPageResolver` only so the projection reaches its match states; the subject is `DiscussionReadProjection`'s wire DTO, as earlier units judged (`domain/page.md`, and the discussion-reads section above). Two more mock the resolver or pass `mockk()`. The eighth, which asserts the resolver's `Match::ById` on the wire, has a row below.
- `frameworks/mcp/McpDiscussionFixture.kt` (a harness that wires the resolver and the labeler, and wraps the transport facade to count calls) and `RuntimeCompositionArchitectureTest.kt:175`, `:181` (a source-text check naming `PageService` and `ProposalAuthorLabeler`).

Rust-only tests in this unit, not in the Kotlin suite:
- `discussion_facade::tests::the_facade_is_object_safe_and_shareable`, `proposal_facade::tests::the_facade_is_object_safe_and_shareable`.
- `proposal_facade::tests::the_audit_resource_strings_are_the_kotlin_strings`.
- `proposal_author_labeler::tests::agent_label_comes_from_the_token_or_its_id_and_anonymous_is_the_synthetic_triple`.
- `discussion_page_resolver::tests::a_bound_page_missing_from_the_snapshot_is_unavailable_not_orphaned`: the portable half of the limbo test below. Red when the absence condition's `&&` becomes `||`.
- `page_service::tests::a_live_canonical_path_wins_over_an_alias` and `page_service::tests::an_alias_uses_the_targets_root_and_id`: real `IndexBuilder` over crate fakes, supplied snapshots, and `page_at`/`html_at` payload checks. Pin canonical precedence and cross-root alias identity, including a shared page id in both roots.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/ProposalAuthorLabelerTest.kt | builtin-human label resolves via the narrow displayNameById, never findById (no credential-hash load) | `proposal_author_labeler::tests::builtin_human_label_resolves_via_the_narrow_display_name_by_id_never_find_by_id_no_credential_hash_load` | ported, same inputs and expected values |
| domain/service/ProposalAuthorLabelerTest.kt | builtin-human with no display name falls back to externalId | `proposal_author_labeler::tests::builtin_human_with_no_display_name_falls_back_to_external_id` | ported, same inputs and expected values |
| domain/service/ProposalAuthorLabelerTest.kt | proxy-human (non-builtin issuer) labels with externalId and touches no repository | `proposal_author_labeler::tests::proxy_human_non_builtin_issuer_labels_with_external_id_and_touches_no_repository` | ported, same inputs and expected values |
| domain/service/DiscussionPageResolverTest.kt | resolution goldens | `discussion_page_resolver::tests::resolution_goldens` | ported, same inputs and expected values. The one-argument `AbsenceClassifier(idMap)` (ContentPolicyTestConstructors.kt:9) uses `allowAllPolicies()`, whose default is `RootName.PRIMARY` only (IndexHarness.kt:226); the port passes the same map |
| domain/service/DiscussionPageResolverTest.kt | an id map only rename is unavailable while its old binding is in limbo | deferred | needs AbsenceWorld (T1). After `applyProofs` the id map's answer must change, which needs the AbsenceWorld fixture over the shared app DB. Both SQL repositories are ported (`ledger/store/sqldelight.md`). The first two assertions (bound, missing from the snapshot, unavailable with and without the path) are pinned by `discussion_page_resolver::tests::a_bound_page_missing_from_the_snapshot_is_unavailable_not_orphaned`. This is the only Kotlin test that reaches the `Unavailable` arm of the absence decision (DiscussionPageResolver.kt:40-44): no ported test seeds a binding, so flipping that `&&` to `\|\|` passes all five. Its first two assertions (bind `guide/old.md` to `pageId(5)`, then `Unavailable` with and without the path) need only `MemIdMap::bind` |
| domain/service/DiscussionPageResolverTest.kt | root down is unavailable | `discussion_page_resolver::tests::root_down_is_unavailable` | ported, same inputs and expected values |
| domain/service/DiscussionPageResolverTest.kt | resolution is keyed per root | `discussion_page_resolver::tests::resolution_is_keyed_per_root` | ported, same inputs and expected values |
| domain/service/DiscussionPageResolverTest.kt | a non scope root is refused | `discussion_page_resolver::tests::a_non_scope_root_is_refused` | ported, same inputs. Kotlin asserts the exact message; `should_panic(expected)` matches a substring, and the exact text is pinned by `discussion_sync_state::tests::a_root_outside_the_scope_is_refused_by_every_call` |
| domain/service/DiscussionPageResolverTest.kt | an id map failure never resolves to orphaned | `discussion_page_resolver::tests::an_id_map_failure_never_resolves_to_orphaned` | ported, same inputs and expected values |
| frameworks/discussion/DiscussionWireGoldenTest.kt | page-level list and detail preserve null wire fields and raw Markdown safety | deferred | its golden holds `"resolution":"by_id"`, the projection's wire name (DiscussionReadProjection.kt:210) for the real resolver's `Match::ById`. `DiscussionReadProjection` is ported in `plainbase-guard`. Needs `FlexmarkRenderer` and `DiscussionWorld` (T2). Also a row in `domain/page.md`. The resolver half is `discussion_page_resolver::tests::resolution_goldens` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | preview checks read-only topology before page or discussion I O without an audit | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | preview resolves a quote from the same page snapshot without an audit | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | start audits the resolved page root and uses its current indexed path | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | missing ownership facts allow an audit but never call the writer | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | a known holder and an uninspectable second claimant use a bare audit and refuse | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | two confirmed holders require a pin and never choose a root by order | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | an unknown third claimant keeps precedence over two confirmed holders | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | invalid and unbound pins are refused only after a bare allowed decision | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | missing author and starter facts refuse after an allowed gate | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | known unreadable and incomplete facts refuse after one allowed decision | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | enforced anonymous receives one denied audit before a target refusal | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | availability is checked after the bare decision on uncertain claimants | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | a pinned failed row retains its root and a purge may use the raw writer | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | read-only and object topology deny before an unavailable root or store lookup | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | a synced malformed marker yields an audited unreadable refusal | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService`, MockK collaborators and `DiscussionWorld`'s reads and writer (T2, `realFixture` at GuardedDiscussionFacadeTest.kt:495); no Ktor harness. Blocker: the guarded facade and T2; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | an unsynced malformed or oversized comment can be purged through the real store | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService`, MockK collaborators and `DiscussionWorld`'s reads and writer (T2, `realFixture` at GuardedDiscussionFacadeTest.kt:495); no Ktor harness. Blocker: the guarded facade and T2; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | synced failed row and unsynced marker I O failure return 503 | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService`, MockK collaborators and `DiscussionWorld`'s reads and writer (T2, `realFixture` at GuardedDiscussionFacadeTest.kt:495); no Ktor harness. Blocker: the guarded facade and T2; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | disabled pins deny every write and preview before claims author or bytes | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | disabled-only unpinned ID operations keep allowed null-root audit then missing | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | disabled claimant cannot add ambiguity or unknown-root refusal to enabled ID lookup | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/GuardedDiscussionFacadeTest.kt | synthetic topology change exercises the defensive second detail check before projection | deferred | tests `GuardedDiscussionFacade` (frameworks/ktor, `plainbase-guard`, not ported) over a real `PolicyService` and MockK collaborators (GuardedDiscussionFacadeTest.kt:504-563); no Ktor harness. Blocker: the guarded facade; the projection its fixture builds is `discussion_read_projection.rs`. The trait it implements is `discussion_facade.rs` |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Ok edit: a valid edit yields ProposeCommand.Edit with the UTF-8 proposed_content bytes | `plainbase_protocol::propose_command_parser::tests::ok_edit_a_valid_edit_yields_propose_command_edit_with_the_utf_8_proposed_content_bytes` | Ported with the same edit request and expected UTF-8 bytes for `edited 🚀`. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an unknown root on a CREATE is invalid_root - and the CODE rides on the parse, so both surfaces answer it | `plainbase_protocol::propose_command_parser::tests::an_unknown_root_on_a_create_is_invalid_root_and_the_code_rides_on_the_parse_so_both_surfaces_answer_it` | Ported with the same unregistered create root, `invalid_root` code and root name in the message. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an OMITTED root on a CREATE is invalid_root - never a silent proposal into main | `plainbase_protocol::propose_command_parser::tests::an_omitted_root_on_a_create_is_invalid_root_never_a_silent_proposal_into_main` | Ported with the same omitted create root, `invalid_root` code and exact `a create requires root` message. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an EDIT with NO root still parses - the pin is optional, and omitted means resolve from the page id | `plainbase_protocol::propose_command_parser::tests::an_edit_with_no_root_still_parses_the_pin_is_optional_and_omitted_means_resolve_from_the_page_id` | Ported with the same rootless edit request and expected `Edit` command. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an ILLEGAL-SLUG root is the SAME invalid_root, never a 500 - a wire string can fail two ways, one answer | `plainbase_protocol::propose_command_parser::tests::an_illegal_slug_root_is_the_same_invalid_root_never_a_500_a_wire_string_can_fail_two_ways_one_answer` | Ported with the same `Not A Root` create root and expected `invalid_root` code. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | a create into a REGISTERED extra root parses to that root | `plainbase_protocol::propose_command_parser::tests::a_create_into_a_registered_extra_root_parses_to_that_root` | Ported with the same registered `archive` create request and expected command root. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | every OTHER malformed field keeps its EXISTING code byte-for-byte (the new code is additive, not a reshape) | `plainbase_protocol::propose_command_parser::tests::every_other_malformed_field_keeps_its_existing_code_byte_for_byte_the_new_code_is_additive_not_a_reshape` | Ported with the same missing create target path and expected `invalid_propose_request` code. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | an EDIT root pin is GRAMMAR-only here: an unregistered-but-legal slug parses (no pre-auth leak); a malformed one is invalid_root | `plainbase_protocol::propose_command_parser::tests::an_edit_root_pin_is_grammar_only_here_an_unregistered_but_legal_slug_parses_no_pre_auth_leak_a_malformed_one_is_invalid_root` | Ported with the same edit pins, preserving `nosuchroot` and rejecting `Not A Root` with `invalid_root`. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Ok create: a valid create yields ProposeCommand.Create with the target path + bytes | `plainbase_protocol::propose_command_parser::tests::ok_create_a_valid_create_yields_propose_command_create_with_the_target_path_bytes` | Ported with the same create request, expected `notes/new.md` path and UTF-8 bytes for `新規`. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid shared-field rows | `plainbase_protocol::propose_command_parser::tests::invalid_shared_field_rows` | Ported with the same blank content, blank rationale and unsupported operation inputs and exact refusal messages. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid edit rows | `plainbase_protocol::propose_command_parser::tests::invalid_edit_rows` | Ported with the same missing and malformed edit page IDs and base hashes and exact refusal messages. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid create rows | `plainbase_protocol::propose_command_parser::tests::invalid_create_rows` | Ported with the same contradictory create page ID and base hash, missing target path and exact refusal messages. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | validation precedence preserves the first invalid field and exact code/message | `plainbase_protocol::propose_command_parser::tests::validation_precedence_preserves_the_first_invalid_field_and_exact_code_message` | Ported with all twelve precedence inputs and the same first refusal code and exact message for each. |
| frameworks/ktor/routes/ProposeCommandParserTest.kt | Invalid target_path rows reject traversal / absolute / empty-segment for BOTH edit and create | `plainbase_protocol::propose_command_parser::tests::invalid_target_path_rows_reject_traversal_absolute_empty_segment_for_both_edit_and_create` | Ported with the same three invalid paths on both edit and create and the same exact refusal messages. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject structural fields before selection size | `plainbase_protocol::discussion_request_parser::tests::should_reject_structural_fields_before_selection_size` | Ported with the same inputs, HTTP status and expected code. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should parse one effective JSON value and preserve comment bytes | `plainbase_protocol::discussion_request_parser::tests::should_parse_one_effective_json_value_and_preserve_comment_bytes` | Ported with the same duplicate body fields and expected body and anchor. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject an already decoded deeply nested tree with a typed refusal | `plainbase_protocol::discussion_request_parser::tests::should_reject_an_already_decoded_deeply_nested_tree_with_a_typed_refusal` | Ported with the same 64-, 65- and 12,000-level trees and the same acceptance and typed refusals. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should count only JSON containers outside quoted strings | `plainbase_protocol::discussion_request_parser::tests::should_count_only_json_containers_outside_quoted_strings` | Ported with the same inputs, acceptance and typed refusals. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should accept only exact anchor forms and bounded decimal offsets | `plainbase_protocol::discussion_request_parser::tests::should_accept_only_exact_anchor_forms_and_bounded_decimal_offsets` | Ported with the same inputs, expected selection and refusal codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject client commit and stored capture fields | `plainbase_protocol::discussion_request_parser::tests::should_reject_client_commit_and_stored_capture_fields` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should enforce comment byte bounds without altering content | `plainbase_protocol::discussion_request_parser::tests::should_enforce_comment_byte_bounds_without_altering_content` | Ported with the same inputs, expected byte count and refusal codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should parse IDs, cursors and query limits with strict token grammar | `plainbase_protocol::discussion_request_parser::tests::should_parse_ids_cursors_and_query_limits_with_strict_token_grammar` | Ported with the same inputs, expected IDs, limit and refusal codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject wrong field types hashes and anchor shapes | `plainbase_protocol::discussion_request_parser::tests::should_reject_wrong_field_types_hashes_and_anchor_shapes` | Ported with the same inputs and outcomes, using `empty(None)` for Kotlin's `empty(null)`. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should enforce quote UTF-8 bytes and preserve paired surrogate text | `plainbase_protocol::discussion_request_parser::tests::should_enforce_quote_utf_8_bytes_and_preserve_paired_surrogate_text` | Ported with the same inputs and expected codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should reject malformed canonical IDs and query duplicates | `plainbase_protocol::discussion_request_parser::tests::should_reject_malformed_canonical_ids_and_query_duplicates` | Ported with the same inputs, expected list state and refusal codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should select MCP list mode and enforce required strings and query types | `plainbase_protocol::discussion_request_parser::tests::should_select_mcp_list_mode_and_enforce_required_strings_and_query_types` | Ported with the same inputs, expected list arguments and refusal codes. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should preflight MCP Unicode depth and serialized byte cap before field grammar | `plainbase_protocol::discussion_request_parser::tests::should_preflight_mcp_unicode_depth_and_serialized_byte_cap_before_field_grammar` | Ported with the same inputs and expected codes, using a UTF-16 `JsonText` key for the lone surrogate. |
| frameworks/protocol/DiscussionRequestParserTest.kt | should accept only four closed MCP argument forms | `plainbase_protocol::discussion_request_parser::tests::should_accept_only_four_closed_mcp_argument_forms` | Ported with the same inputs, expected start and comment bodies, page anchor and refusal codes. |
| frameworks/protocol/ProposeCommandParserNativeTest.kt | command parsing preserves compact ids roots paths precedence and UTF-8 bytes | `plainbase_protocol::propose_command_parser::tests::command_parsing_preserves_compact_ids_roots_paths_precedence_and_utf_8_bytes` | Ported with the same compact ID, roots, paths and UTF-8 content, including the exact unknown-root refusal before path validation. |
| frameworks/protocol/ProposeCommandParserNativeTest.kt | canonical id grammar accepts uppercase hyphenated and rejects compact malformed forms | `plainbase_protocol::canonical_ids::tests::canonical_id_grammar_accepts_uppercase_hyphenated_and_rejects_compact_malformed_forms` | Ported with the same uppercase hyphenated acceptance, three malformed inputs and shared matcher identity check. |

## Round 7 MutatingFacade and SearchService

Found by `rg` over both test trees for `SaveRequest`, `SaveResult`, `CreateOutcome`, `AssetWriteOutcome`, `ReindexResult`,
`WriteOrigin`, `MutatingFacade`, `SearchService`, `SearchPayload`, `SearchHitPayload`, `searchService.search(` and the
facade's call sites (`mutate.save(`, `mutate.create(`, `mutate.rescan(`, `mutate.reindex(`). Each hit was read for whether
the assertion is on this unit's output. Left out, as fixtures for another subject: the write-counting and hold seams in
`ServerRunTest.kt` (the three `object : MutatingFacade by ...` overrides, inside the tests at :679, :741 and :835, which
test the server's drain), the fake facades in `ProposalAuthzRouteTest.kt` (`UnusedMutatingFacade`) and
`ProposalApplyAuthzRouteTest.kt` (the test at :455, whose subject is the apply's mapping of `Unreadable`), the
`SearchService` constructions in `RestHarness.kt`, `AuthRouteHarness.kt`, `NativeRestWiring.kt`,
`GuardedApplicationFactoryTest.kt`, `IndexBuilderCheckpointTest.kt` and `ContentPolicyTestConstructors.kt`, and
`ServerLifecycleLauncher.kt`, which is a launcher. Route tests that assert only HTTP status and name neither a type nor a
facade method exercise `GuardedMutatingFacade` and `GuardedReadFacade` through HTTP. They are not rows here, and the guard
and route units' ledgers own them. The search route tests that assert the grammar's messages, accepted values or echoed
`query` are rows below (found by `rg` for the four messages and `invalid_query`). Left out of `SearchGrammarTest.kt`, whose
subject is the route or the engine: the two root tests (`invalid_root` comes from `GuardedReadFacade`), `+` decoding, the
repeated `q`, unknown parameters, operator characters and malformed percent-escapes. `McpSurfaceTest.kt` (:113) compares the
MCP search tool with REST and belongs to the MCP unit.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/SearchServiceTest.kt | a hit whose page left the published snapshot is dropped; total stays engine-truth (§B7/§A2) | deferred | needs IndexHarness (real LocalContentStore and the app-DB id map over a temp tree; plainbase-testkit not started). An in-crate `IndexBuilder` over the shared fakes cannot rebuild: `absence_classifier::tests::MemIdMap` answers `MemIdMap does not model bindings`, and the id map that does (`Ids` in write_pipeline.rs's tests) is private to that module. The assembly half is pinned by Rust-only `search_service::tests::a_hit_whose_page_left_the_snapshot_is_dropped_and_the_total_stays_engine_truth`, over a snapshot built with `PageIndex::new` |
| domain/service/SearchServiceTest.kt | a hit whose ROOT is not serving is dropped at assembly; total stays engine-truth (ADR-0011 D5) | deferred | needs IndexHarness and its `availability.markUnavailable` on the real holder; the rebuild blocker is the one in the first row. Pinned by `search_service::tests::a_hit_on_a_root_that_is_not_serving_is_dropped_and_the_total_stays_engine_truth`, over a `Snapshot` that already marks the root. The marking step (`RootAvailability::mark_unavailable`) and the served-before-marking half are not exercised by that test |
| domain/service/SearchServiceTest.kt | a stale engine hit for a path hidden by root policy is dropped during hydration | deferred | needs IndexHarness; the rebuild blocker is the one in the first row. Pinned by `search_service::tests::a_hit_whose_path_the_root_policy_hides_is_dropped_during_hydration` |
| domain/service/SearchServiceTest.kt | a hit the engine indexed under ANOTHER root is dropped - one root's snippet is never served as another's | deferred | needs IndexHarness; the rebuild blocker is the one in the first row. Pinned by `search_service::tests::a_hit_the_engine_indexed_under_another_root_is_dropped` |
| domain/service/SearchServiceTest.kt | a hit whose heading left the snapshot degrades to a page-level hit (§B7: stale anchors never emitted) | deferred | needs IndexHarness and the real renderer: the page's `## Setup` heading comes from parsing its markdown, and no Rust `MarkdownRenderer` exists yet. Pinned by `search_service::tests::a_hit_whose_heading_left_the_snapshot_degrades_to_a_page_level_hit` |
| domain/service/SearchServiceTest.kt | display fields come from the snapshot: title, url, and the recomputed breadcrumb incl. skipped levels (§B7) | deferred | needs IndexHarness and `writePage` over a temp tree (the markdown is parsed by the real renderer). Pinned by `search_service::tests::display_fields_come_from_the_snapshot_and_the_breadcrumb_skips_sibling_levels` over a fabricated page; the citation URI check is the same string |
| domain/service/SearchServiceTest.kt | §A1 validation rejects before any engine call: the provider is never queried for an invalid request | `search_service::tests::over_a_real_index_builder::a1_validation_rejects_before_any_engine_call_the_provider_is_never_queried_for_an_invalid_request` | ported over a real `IndexBuilder` built from the crate's fakes (`MemIdMap`, `FakeContentStore`, `NoRetirements`, `NoTopology`, local history, alias, checkpoint, frontmatter and renderer fakes). The same eight invalid inputs; a counting provider stands in for the unstubbed mock. Kotlin's leading `harness.builder.rebuild()` is left out: `MemIdMap` models no bindings, and validation never reads the snapshot. Adds a control: one valid request reaches the provider once. Red when the provider is called before the grammar (8 calls, not 0) |
| frameworks/ktor/SearchGrammarTest.kt | q boundary: 512 UTF-16 code units is accepted, 513 is rejected (§A1) | deferred | needs the search route and the REST harness, not ported. Asserts the echoed `query` holds 512 units and a 513-unit `q` answers 400. The grammar side is pinned by `search_service::tests::the_query_bound_counts_utf16_units_so_a_supplementary_character_costs_two` and `grammar_rejects_each_violation_with_the_kotlin_message_before_any_query` |
| frameworks/ktor/SearchGrammarTest.kt | q is trimmed before validation and echoed trimmed (§A2 query field) | deferred | needs the search route and the REST harness. The trim is pinned by `search_service::tests::q_is_trimmed_with_the_kotlin_whitespace_set`; no Rust test carries a trimmed `q` from `grammar` into `SearchPayload::query` |
| frameworks/ktor/SearchGrammarTest.kt | limit range is 1–100 inclusive with default 20; offset is 0–10000 inclusive with default 0 (§A1) | deferred | needs the search route and the REST harness. The defaults are pinned by `grammar_rejects_each_violation_with_the_kotlin_message_before_any_query` and offset 0 by `int_parameters_follow_kotlin_to_int_or_null`. `search_service::tests::over_a_real_index_builder::the_limit_and_offset_bounds_are_inclusive` accepts limit 1 and 100 and offset 0 and 10000 |
| frameworks/ktor/SearchGrammarTest.kt | limit/offset ceilings are accepted exactly (limit=100, offset=10000) | deferred | needs the search route and the REST harness. `search_service::tests::over_a_real_index_builder::the_limit_and_offset_bounds_are_inclusive` accepts both ceilings and fails if `bounded_int` uses `(min..max)` |
| frameworks/ktor/SearchGrammarTest.kt | lenient int forms - pinned de facto behavior of the strict-integer rule | deferred | needs the search route and the REST harness; the raw `+` case is the route's form decoding. A leading sign is pinned by `int_parameters_follow_kotlin_to_int_or_null` (`+7` accepted, ` 7` refused); a leading zero (`020`) is not |
| frameworks/ktor/SearchGrammarTest.kt | the 512-unit limit measures the TRIMMED q - trailing whitespace beyond 512 raw units is fine | deferred | needs the search route and the REST harness. No Rust test trims a `q` longer than 512 units back to 512 |
| frameworks/ktor/SearchGoldenTest.kt | invalid_query error envelopes match the frozen goldens (§A1/§A5; messages name the rule) | deferred | needs the search route and the REST harness. The four messages equal the `message` fields of `golden/rest/error-invalid-query-{blank-q,overlong-q,limit,offset}.json` byte for byte, and `grammar_rejects_each_violation_with_the_kotlin_message_before_any_query` pins them for the same violations |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen zero-hit golden (empty result is success, §A1) | deferred | needs the search route, the REST harness and an engine. Asserts this unit's payload (`query`, `engine`, `limit`, `offset`, `total` 0, empty `hits`) against `search-zero-hit.json` |
| frameworks/ktor/SearchRouteShapeContract.kt | an §A1 violation answers the frozen error-envelope shape with the cross-engine code | deferred | abstract route contract; `search.md` sends this test here. Needs the route and an engine. Asserts the `invalid_query` code for an empty `q` |
| native: frameworks/ktor/SearchRouteNativeTest.kt | search endpoint serves assembled hits and the invalid_query envelope natively | deferred | needs the search route in the native image, not ported. Also a row in `page.md` |
| frameworks/ktor/SearchRootScopeTest.kt | root scope reaches the real engine before pagination and authorization precedes root disclosure | deferred | needs IndexHarness over two temp roots, the FTS5 engine and the REST harness. Asserts the engine `total` and the scoped hit's `root`, which depend on `execute` passing `root` into `SearchQuery::root_filter`; no Rust test checks the query `execute` builds |
| frameworks/ktor/FacadeGuardTest.kt | save(editor) mints the grant and writes; save(viewer) throws and never reaches the mutator | deferred | The save path is ported in `guarded_mutating_facade.rs`. The request defaults are pinned by `mutating_facade::tests::save_request_new_fills_the_kotlin_defaults_and_keeps_the_pin_explicit`. Needs the guarded route-context harness in `guard-smoke` |
| frameworks/ktor/FacadeGuardTest.kt | a denied save audits exactly one denied-EDIT row (the audited edit-check precedes any read) | deferred | The ported save tests `anonymous_denial_precedes_ambiguity_absence_and_availability_disclosure` and `editability_denial_precedes_a_known_root_outage` run the audited gate with the SQLite audit store. Needs `guard-smoke` coverage in the guarded route-context harness |
| frameworks/ktor/FacadeGuardTest.kt | rescan is manage-gated: viewer denied, admin reaches the rebuild | deferred | needs `GuardedMutatingFacade` and a real `IndexBuilder::rebuild` over IndexHarness |
| frameworks/ktor/AdminRouteTest.kt | the single-flight returns InFlight to a concurrent reindex; the flag releases for the next call | deferred | the in-flight flag lives in `GuardedMutatingFacade` (not ported), and the test parks a real rebuild through the REST harness. `ReindexResult::{Done, InFlight}` is the shape both sides share; no Rust test drives the flag |
| frameworks/ktor/ProposalApplyRootPinTest.kt | an approved edit lands in the root it was filed against, even when another root now shares the page id | deferred | The ported save tests `direct_agent_save_validates_the_pin_and_uses_its_page_path_and_agent_identity` and `bare_tombstone_reports_page_deleted_and_an_unbound_pin_reports_page_not_found` drive `SaveRequest::expected_root`. The guarded apply path is ported. Needs `guard-policy` coverage over `IndexHarness` |
| frameworks/ktor/ProposalApplyRootPinTest.kt | the pin does not disturb a same-root apply: the edit still lands where it was approved | deferred | same as the row above |
| frameworks/ktor/ProposalContentPolicyTest.kt | hidden proposals disclose nothing and remain pending until the target is re-included | deferred | The guarded save and proposal paths are ported. Needs IndexHarness and the REST harness. Asserts `SaveResult::PageNotFound` on a hidden target |
| frameworks/ktor/ProposalContentPolicyTest.kt | new proposals outside configured scope are rejected without persistence | deferred | needs the same harness. Asserts `CreateOutcome.DirectCreated(...).outcome` (:303) |
| frameworks/ktor/ProposalContentPolicyTest.kt | standalone Mermaid files are refused by both proposal and direct create guards | deferred | needs the same harness. Asserts `CreateOutcome.DirectCreated(...).outcome` (:337) |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | approved OUT-of-glob create LANDS (the PROPOSAL_APPLY bypass); + an off-mode AGENT approver still lands (keys on WriteOrigin, not principal) | deferred | The guarded create bypass for `WriteOrigin::ProposalApply` and the guarded proposal apply path are ported. Needs the create-apply harness with real Git history |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | in-glob COMMIT agent create is git-attributed to the agent (author == committer == the agent identity) | deferred | Needs the create-apply harness with real Git history. The guarded create path and its labeler are ported. Asserts `CreateOutcome::DirectCreated` from `mutate.create` with `WriteOrigin::DirectPut`. |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | 6a: ADMIN-Human approving an OUT-of-glob proposal applies cleanly (the apply is never glob-checked) | deferred | Needs the REST harness. The guarded proposal apply path is ported. The `WriteOrigin` enum is ported, and the guarded save path takes the direct branch for `WriteOrigin::ProposalApply` |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | 6b: an off-mode AGENT approver direct-applies an OUT-of-glob proposal: page updates, APPLIED, no phantom, no 500 | deferred | same as 6a |
| GrantUnforgeabilityTest.kt | the scan sees the production tree and the grant + policy files (anti-vacuous floor) | not applicable | a source scan. `GuardedMutatingFacade.kt` appears only as a name in its expected file list |
| GrantUnforgeabilityTest.kt | no production file outside PolicyService mints a grant or calls grantForTests* | not applicable | a source scan for grant minting. This unit mints no grant: the trait takes a `Principal` |
| ChokePointArchitectureTest.kt | the scan sees every expected file in every registered root | not applicable | a source scan whose expected list names `GuardedMutatingFacade` |
| ChokePointArchitectureTest.kt | no route-facing source references a raw mutator type, facade impl, or grant mint | not applicable | a source scan that forbids the facade impl's name in route sources. It tests the Kotlin tree, not this unit's output |
| RuntimeCompositionArchitectureTest.kt | ServingRuntime has one declaration, one scoped construction, and a concrete projection | not applicable | asserts the text of a Koin-era composition (`val searchService: SearchService = serving.searchService`). Koin is dropped; the Rust composition root is explicit |
| frameworks/koin/IndexModuleWiringTest.kt | the serving projection keeps the observed graph shared and defers request-time root status | not applicable | Koin wiring: asserts that `app.koin.get<SearchService>()` returns the served instance. Koin has no Rust counterpart |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | compares the Kotlin service tree against `EXPECTED_SERVICE_PATHS`, which names `MutatingFacade.kt` and `SearchService.kt`. A scanner test; no behavior of this unit |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | compares the declared types against `EXPECTED_SERVICE_DECLARATIONS`, which names this unit's types. A scanner test |
| domain/service/IndexCollaboratorAuthorityTest.kt | loadability and source ownership cross-check | not applicable | cross-checks declaration ownership against the same inventory (:2309). A scanner test |

### Rust-only tests for this unit

These pin behavior with no Kotlin test row of its own, or give the Kotlin rule a Rust-side check the Kotlin suite lacks.

- `search_service::tests::over_a_real_index_builder::the_limit_and_offset_bounds_are_inclusive`: limit 1 and 100 and offset
  0 and 10000 are accepted (SearchService.kt:166, inclusive at both ends; the Kotlin check is SearchGrammarTest "ceilings
  are accepted exactly", through the route). Red when the range is half-open.

- `search_service::tests::grammar_rejects_each_violation_with_the_kotlin_message_before_any_query` also carries the defaults
  (`q` accepted, limit 20, offset 0) and is the grammar half of the SearchServiceTest row above.
- `search_service::tests::the_query_bound_counts_utf16_units_so_a_supplementary_character_costs_two` (hazard 1, SearchService.kt:64):
  256 supplementary characters are 512 UTF-16 units and pass, 257 fail.
- `search_service::tests::q_is_trimmed_with_the_kotlin_whitespace_set` (hazard 5, SearchService.kt:59): U+001C to U+001F are
  trimmed, U+0085 is kept.
- `search_service::tests::int_parameters_follow_kotlin_to_int_or_null` (hazard 8, SearchService.kt:166): `+7` and an Arabic-Indic
  seven are accepted, `-0` is zero for the offset, and a space, a trailing space, a lone sign, an underscore and the overflow
  value are refused.
- `search_service::tests::a_payload_hit_compares_its_score_like_kotlin_double_compare` (hazard 14, SearchService.kt:209): any
  NaN equals any NaN, and `0.0` differs from `-0.0`.
- `mutating_facade::tests::mutating_facade_is_object_safe_and_thread_safe`: the port is object-safe and `Send + Sync`.

## Round 7 AdoptionPass

This unit adds `AdoptionPass`, `AdoptionPassSource` (Kotlin's nested `AdoptionPass.Source`), `AdoptionPassPorts`,
`AdoptionSourceError` (the constructor's `require` refusals), `AdoptionPassError` (D3's split enum for this body),
`IntentResult`, `Mode`, `Disposition`, `PageReport`, `Report`, `PlannedWrite`, `Plan`, `PlanStale` and
`AdoptWriteFailed` (`adoption_pass.rs`).

Found by `rg` over both test trees (`server/src/test/kotlin/`, `server/src/nativeTest/kotlin/`) for `AdoptionPass`,
`AdoptCommand`, `PlanStale`, `AdoptWriteFailed` and `adopt`, then each hit read for whether its assertion is on this
unit's output. AdoptionPassTest's own harness is `withHarness` (`AdoptionPassTest.kt:687-704`): a `LocalContentStore`
over a copy of `Fixtures.demoDocs` (`frameworks/filesystem`) and `SqlDelightIdMapRepository` on
`DatabaseFactory.createInMemoryDriver()` (`frameworks/sqldelight`), plus `withTwoRoots` (:668-677) for a second temp
tree. Those are real adapters, which the testkit provides (T1). Every scenario in that file except the constructor case
also scans the demo-docs pages, so a fake-backed run is a different input; where the same branch can be driven over
in-crate fakes, a Rust-only test pins it and the row names it.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/AdoptionPassTest.kt | duplicate source roots are refused before rank can silently choose a winner | `adoption_pass::tests::duplicate_source_roots_are_refused_before_rank_can_silently_choose_a_winner` | ported. Kotlin builds the duplicate source over a `LocalContentStore` it never reads (the constructor refuses before any scan), so the Rust source is a fake store; the same `shouldContain` text is asserted, plus the exact variant |
| domain/service/AdoptionPassTest.kt | zero-write proof: default adoption assigns ids to all pages and the directory checksum is identical | deferred | needs `withHarness` (T1) and asserts binary-at-rest through `queryLong` (`frameworks/sqldelight`) below the adapter. RECORD's zero CAS calls and its unmaterialized binds are pinned over fakes by `record_binds_in_rank_then_frontmatter_then_utf16_path_order_and_writes_no_file` |
| domain/service/AdoptionPassTest.kt | dry-run lists exactly the unmaterialized pages and the would-refuse pages, and writes nothing | deferred | needs `withHarness` (T1). PREVIEW persisting nothing, its dispositions and the refusal message are pinned by `preview_persists_nothing_and_plans_the_patchers_exact_bytes`. Also a row under "FrontmatterPatcher" and in `model.md` |
| domain/service/AdoptionPassTest.kt | materialize: 100% of accepted pages patched (single-insertion byte-diff), second run = zero writes | deferred | needs `withHarness` (T1) and a recording decorator over `LocalContentStore`. Intent before write, the CAS of the patcher's bytes over the read's hash, and the mark are pinned by `materialize_announces_each_write_then_writes_the_planned_bytes_then_marks_the_binding`; the second run's zero writes needs the real store's rewritten files. Also rows under "FrontmatterPatcher", "PageIdentityService" and in `model.md` |
| domain/service/AdoptionPassTest.kt | duplicate-id fixture: the previously-bound path keeps the id, the copy is reassigned and the issue persisted | deferred | needs `withHarness` (T1) and `livePathOf` (`frameworks/ktor`). The copy's MINTED source, MAPPED disposition (AlreadyPresent, never written) and `DuplicateId` are pinned by `a_copied_frontmatter_id_is_reassigned_mapped_and_never_overwritten`; rescan stability needs the real id map's rows across runs |
| domain/service/AdoptionPassTest.kt | a MATERIALIZED page moved out keeps its id; the id-less newcomer at the vacated path does not inherit it | deferred | needs `withHarness` (T1). The plan half (frontmatter first, the path-reuse gate) is pinned by `a_materialized_page_moved_out_keeps_its_id_and_the_newcomer_at_the_vacated_path_is_minted`; the binding it asserts after the run needs the real id map's displacement, which `MemIdMap` does not model |
| domain/service/AdoptionPassTest.kt | two files swapping ids: adopt reassigns the claimant and does not resolve an id its own bind will refuse | deferred | needs `withHarness` (T1); it asserts the real id map's displacement tombstone (`retiredAt`), which `MemIdMap` does not model. Also a row under "BindingVisibility" |
| domain/service/AdoptionPassTest.kt | intent log: a simulated mid-batch abort leaves a log from which completed/pending is reconstructable | deferred | needs `withHarness` (T1) and a decorator over `LocalContentStore` that throws on the fourth CAS. A live root's CAS IO failure returned unchanged after the re-probe is pinned by `a_cas_io_failure_is_root_unavailable_only_when_the_reprobe_finds_the_root_gone` |
| domain/service/AdoptionPassTest.kt | a page already carrying a valid frontmatter id is honored and bound as materialized | deferred | needs `withHarness` (T1). A frontmatter page planned ALREADY_MATERIALIZED and bound `materialized = true` is pinned by `record_binds_in_rank_then_frontmatter_then_utf16_path_order_and_writes_no_file` |
| domain/service/AdoptionPassTest.kt | cross-root duplicate: the higher-ranked root keeps its own id AND the lower-ranked owner keeps theirs (no contest) | deferred | needs `withTwoRoots` (T1). Pinned by `a_cross_root_duplicate_is_no_contest_in_either_rank_order` (first case) |
| domain/service/AdoptionPassTest.kt | cross-root duplicate: with an extra seated AHEAD of main, both roots STILL keep their own id (order never decides) | deferred | needs `withTwoRoots` (T1). Pinned by the same Rust-only test (second case, the other root seated first) |
| domain/service/AdoptionPassTest.kt | a page's id_map-only claim in another root is honored - a cross-root duplicate is not a contest | deferred | needs `withTwoRoots` (T1). Pinned by the same Rust-only test (third case, an id_map-only claim) |
| domain/service/AdoptionPassTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | needs `withTwoRoots` (T1) |
| domain/service/AdoptionPassTest.kt | a page keeps its frontmatter id even when its stale id_map row names an id another root just claimed | deferred | needs `withTwoRoots` (T1) |
| domain/service/AdoptionPassTest.kt | a visible duplicate cannot displace a hidden materialized incumbent and reinclude restores it | deferred | needs `withHarness` and a `LocalContentStore` with a mutable membership policy (T1). Also a row under "BindingVisibility" |
| domain/service/AdoptionPassTest.kt | the dry run IS the write: PREVIEW's planned bytes are exactly the bytes MATERIALIZE puts on disk | deferred | needs `withTwoRoots` (T1). The two halves over fakes: the planned bytes are the patcher's own output (`preview_persists_nothing_and_plans_the_patchers_exact_bytes`), and the CAS writes exactly the planned bytes over the planned hash (`materialize_announces_each_write_then_writes_the_planned_bytes_then_marks_the_binding`) |
| domain/service/AdoptionPassTest.kt | a root that vanishes BETWEEN the plan and the write aborts the run: no file mutated, no partial binding | deferred | needs `withTwoRoots` with a real tree deleted between the phases (T1). Pinned by `a_root_gone_or_unprobeable_at_apply_aborts_before_the_first_bind`. Also rows under "D3 error types" and in `model.md` |
| domain/service/AdoptionPassTest.kt | a root that vanishes DURING the write loop aborts - it is never RESURRECTED as a partial skeleton tree | deferred | needs `withTwoRoots` and a decorator that deletes the real tree at the first write; its assertion is that the real `LocalContentStore` CAS does not recreate the directory (T1). The pass's half (a store-classified CAS failure passes out unprobed) is `a_classified_or_other_cas_failure_passes_through_without_a_reprobe`. Also a row under "D3 error types" |
| domain/service/AdoptionPassTest.kt | a page deleted after enumeration is skipped without minting or binding an identity | deferred | needs `withHarness` (T1). Pinned by `a_downed_page_read_aborts_unprobed_and_a_never_indexed_vanished_page_is_skipped` (second half) |
| domain/service/AdoptionPassTest.kt | a bind refusal after identity resolution aborts instead of improvising a different owner | deferred | needs `withHarness` (T1) and a delegate over the SQLDelight id map. The Kotlin `check` text (with `root=other` and `path=held.md`) and nothing bound are pinned by `a_refused_bind_aborts_with_the_check_text_before_the_page_is_written` |
| domain/service/AdoptionPassTest.kt | a page EDITED under the plan is not clobbered with the bytes the plan derived from the stale read | deferred | needs `withHarness` (T1): the real store's CAS answers `Mismatch`. The routing (`Mismatch` to `PlanStale` naming the page, no mark) is pinned by `each_cas_arm_but_written_aborts_before_the_mark_with_the_kotlin_text` |
| domain/service/AdoptionPassTest.kt | a configured root this pass has no source for is untouched - the claimant keeps its own id, no contest | deferred | needs `withHarness` (T1). Also a row under "BindingVisibility" and in `model.md` |
| domain/service/AdoptionPassTest.kt | PREVIEW over a same-id page in a sourceless root persists NOTHING - no bind, no row, no issue | deferred | needs `withHarness` (T1). PREVIEW persisting nothing is pinned by `preview_persists_nothing_and_plans_the_patchers_exact_bytes`. Also a row under "BindingVisibility" and in `model.md` |
| domain/service/AdoptionPassTest.kt | a binding under an UNREGISTERED root coexists with the live main claim - no supersede, no issue (detached, D2) | deferred | needs `withHarness` (T1). Also a row under "BindingVisibility" and in `model.md` |
| domain/service/AbsenceClassifierTest.kt | adopt ABORTS on an unverified absence - it writes ids into the operator's own files, and it will not guess | deferred | needs `ClassifierWorld`'s real adapters (T1): a `LocalContentStore` over a temp tree holding `doc.md`, delegated to for its walk and answering `NoBytes` to every classified read, IndexHarness's SQLDelight id map, and `livePathOf` (`frameworks/ktor`). Pinned over fakes by the Rust-only `adoption_pass::tests::adopt_aborts_on_an_unverified_absence_it_writes_ids_into_the_operators_own_files_and_it_will_not_guess`: a fake store lists `doc.md` with no bytes, with the same unmaterialized binding, rank (`{ 0 }`), registered roots and allow-all policies; it asserts `AbsenceUnverified` with root PRIMARY (also its `doc.md` subject) and the binding unchanged (`binding_in_root` in place of `livePathOf`). Also rows under "D3 error types" and "Round 6 U1a" |
| domain/service/RequireDistinctIdsTest.kt | AdoptionPass: the SAME plan throws on the arm that makes it durable - no bind, no file rewritten | deferred | needs `DistinctIdsWorld`'s real adapters (T1): `LocalContentStore` over a temp tree, whose file bytes the "no file rewritten" clause reads back, and the SQLDelight id map on an in-memory driver. Pinned over fakes by the Rust-only `adoption_pass::tests::adoption_pass_the_same_plan_throws_on_the_arm_that_makes_it_durable_no_bind_no_file_rewritten`: the same two virgin pages (`alpha.md`, `beta.md`, the same bytes), the same colliding provider, plan MATERIALIZE then `apply`, and the same message substring, with a fake store and `MemIdMap` behind a decorator; "no bind, no file rewritten" is asserted as no bind and no CAS call. Also rows under "PageIdentityService" and "Round 6 U3" |
| frameworks/objectstore/ObjectContentStoreOracleTest.kt | AdoptionPass.MATERIALIZE over the hybrid == over a local store: same dispositions, same patched bytes | deferred | The Rust `HybridFixture` supplies the fake bucket, local mirror and fault-injectable atomics. The oracle still needs the unported `ObjectContentStore` write path and testkit composition (T1) for a second local store, in-memory id maps and deterministic test IDs. |
| frameworks/objectstore/ObjectContentStoreOracleTest.kt | AdoptionPass over the hybrid, injected mid-pass mirror-write failure: the pass surfaces the failure fail-closed, the bucket keeps the durable patched bytes, and a later hydrate heals the mirror | deferred | Needs the unported `ObjectContentStore` bucket-first write and hydrate paths and the in-memory id-map testkit composition (T1). The Rust `HybridFixture` already provides failing mirror atomics and access to the fake bucket's stored bytes. The pass's half (`Unreadable` with `target_mutated = true` becomes `AdoptWriteFailed` carrying it, with the durable-at-the-authority text) is pinned by `each_cas_arm_but_written_aborts_before_the_mark_with_the_kotlin_text` |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids --dry-run lists the unmaterialized and would-refuse pages, prints the caveat, writes nothing | deferred | also a row under "FrontmatterPatcher". Needs `AdoptCommand` (`plainbase-cli`) and its adapters. The pass's half is `preview_persists_nothing_and_plans_the_patchers_exact_bytes` |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids --dry-run against an existing install reads it without changing a byte | deferred | needs `AdoptCommand` and its adapters (the read-only app-DB open) |
| frameworks/cli/AdoptCommandTest.kt | dry run consults the existing id_map: a pasted copy of a mapped id surfaces as duplicate_id | deferred | needs `AdoptCommand` and its adapters |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids intent-logs then materializes; a second run reports zero writes | deferred | also a row under "FrontmatterPatcher". Needs `AdoptCommand` and its adapters. The pass's half of the first run is `materialize_announces_each_write_then_writes_the_planned_bytes_then_marks_the_binding` |
| frameworks/cli/AdoptCommandTest.kt | a failed intent publication prevents the following page write | deferred | needs `AdoptCommand` and its adapters. The pass's half is `a_failed_intent_ends_the_run_after_the_bind_and_before_the_write` |
| frameworks/cli/AdoptCommandTest.kt | plain adopt records identities without touching any file | deferred | needs `AdoptCommand` and its adapters. The pass's half is `record_binds_in_rank_then_frontmatter_then_utf16_path_order_and_writes_no_file` |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids materializes ids in EVERY configured root - not just main | deferred | needs `AdoptCommand` and its adapters |
| frameworks/cli/AdoptCommandTest.kt | the same id in two roots is legal per-root: each root keeps and materializes its OWN claim, no cross-root steal | deferred | needs `AdoptCommand` and its adapters. The pass's RECORD half is `a_cross_root_duplicate_is_no_contest_in_either_rank_order` |
| frameworks/cli/AdoptCommandNativeTest.kt | adopt --write-ids assigns 16-byte ids and a second run performs zero writes | deferred | a native-image test (`@Tag("native")`). Needs `AdoptCommand`, `LocalContentStore`, the file-backed SQLDelight app DB and the native gate |

Left out, read and judged to need no row here:

- `AdoptCommandTest.kt`: the usage errors, the two lock tests (refusal under a held lock, PREVIEW lock-free), the object
  backend's hydrate case, "LOCAL adopt keeps the declared root order and excludes DATA_DIR nested in an extra", "LOCAL
  adopt constructs primary first while reporting the declared root order", the six object-client lifecycle tests, and
  the preflight refusal of an unavailable root (`refuseUnavailableRoots`, AdoptCommand.kt:190, before the pass is built).
  Each asserts the CLI's own parsing, locking, wiring or report rendering.
- `InstallationAdmissionTest.kt:590`, `:647-655` (admission refusals before the pass runs) and `ServerHomeCliTest.kt:108`
  (config loading).
- `IndexCollaboratorAuthorityTest.kt` names `AdoptionPass` in lexical-scanner fixtures and source inventories (:287,
  :2232-2281, :4410, :4495-4498); those tests are source fences with not-applicable rows under "Round 6 U8" and
  "PageIdentityService".
- Comments or source-path lists only: `RootWiringArchitectureTest.kt:44`, `BindingVisibilityTest.kt:16`,
  `RuntimeCompositionArchitectureTest.kt:18`, `ObjectBootOrderTest.kt:14`, `RootCommandNativeTest.kt:20`.
- `MoveFileIntegrationTest.kt` runs `AdoptCommand` as setup; its subject (the move alias) has a row under
  "UrlAliasRegistry".

Rust-only mirrors over fakes of two deferred (T1) Kotlin tests. Each carries its Kotlin test's name and keeps the
Kotlin inputs, with the id map and file assertions restated over the fakes (see each row); neither is the port:

- `adoption_pass::tests::adopt_aborts_on_an_unverified_absence_it_writes_ids_into_the_operators_own_files_and_it_will_not_guess`:
  AbsenceClassifierTest's row above, :423-426
- `adoption_pass::tests::adoption_pass_the_same_plan_throws_on_the_arm_that_makes_it_durable_no_bind_no_file_rewritten`:
  RequireDistinctIdsTest's row above, :348

Rust-only tests in this unit (no Kotlin counterpart), each for an `Err` path, a D3 routing or a rule read from the
Kotlin source:

- `adoption_pass::tests::the_constructor_lists_each_duplicate_once_in_first_occurrence_order_and_refuses_an_unranked_root`:
  :131-138, hazard 3 at :131
- `adoption_pass::tests::record_binds_in_rank_then_frontmatter_then_utf16_path_order_and_writes_no_file`: hazard 2 at
  :143, :275-276 and :409. Seen red when the frontmatter key was inverted and when the path sort compared bytes
- `adoption_pass::tests::preview_persists_nothing_and_plans_the_patchers_exact_bytes`: :241-242, :442-470, the
  byte-exact planned bytes and base hash
- `adoption_pass::tests::a_copied_frontmatter_id_is_reassigned_mapped_and_never_overwritten`: :302-319, :462-463
- `adoption_pass::tests::a_materialized_page_moved_out_keeps_its_id_and_the_newcomer_at_the_vacated_path_is_minted`:
  :275-277, :302-317. Seen red when the frontmatter key was inverted
- `adoption_pass::tests::a_tombstoned_id_is_reserved_within_its_own_root_only`: :316
- `adoption_pass::tests::a_cross_root_duplicate_is_no_contest_in_either_rank_order`: :302-317
- `adoption_pass::tests::a_downed_page_read_aborts_unprobed_and_a_never_indexed_vanished_page_is_skipped`: :423-430
  (`RootDown` unprobed and unmarked through `guarding`'s rethrow arm; `ConfirmedAbsent` skipped)
- `adoption_pass::tests::a_scan_io_failure_is_reprobed_and_every_other_scan_failure_is_returned_unprobed`: :405-433
  under `guarding` with this enum as both its failure and its answer (the walk's and a read's `Io`, the failing
  re-probe, a store's `Other`, an id map failure under the classified read as `Other`)
- `adoption_pass::tests::materialize_announces_each_write_then_writes_the_planned_bytes_then_marks_the_binding`:
  :344-372, the frozen order. Seen red when the intent moved after the write
- `adoption_pass::tests::apply_refuses_a_preview_plan`: the `check` at :345 as a panic with its text
- `adoption_pass::tests::a_root_gone_or_unprobeable_at_apply_aborts_before_the_first_bind`: :349-351. Seen red, with
  ten other tests, when the re-probe was removed
- `adoption_pass::tests::a_refused_bind_aborts_with_the_check_text_before_the_page_is_written`: the `check` at :357 as
  `BindRefused`
- `adoption_pass::tests::a_failed_intent_ends_the_run_after_the_bind_and_before_the_write`: :364, `IntentFailed`
- `adoption_pass::tests::each_cas_arm_but_written_aborts_before_the_mark_with_the_kotlin_text`: :393-398, :488-489,
  :502-505
- `adoption_pass::tests::a_cas_io_failure_is_root_unavailable_only_when_the_reprobe_finds_the_root_gone`: :390-392
  under `guarding` with `E = RootStoreError`
- `adoption_pass::tests::a_classified_or_other_cas_failure_passes_through_without_a_reprobe`: RootLossClassifier.kt:63-64
- `adoption_pass::tests::each_id_map_failure_ends_the_pass_as_the_stores_failure`: :297, :304, :316, :356, :366, :368
- `adoption_pass::tests::each_from_lifts_its_condition_into_its_own_variant`: D3 rule 4, one assertion per `From`
- `adoption_pass::tests::only_an_io_failure_is_a_root_loss_candidate`: the `RootLossCandidate` impl

## Round 7 discussion internals

This unit adds `AnchorMatches` and `DiscussionAnchorMatch` (`anchor_matches.rs`), `DiscussionReparser`,
`ReparseOutcome`, `ReparseRootResult` and `DiscussionReparserError` (`discussion_reparser.rs`), and
`DiscussionPublicationSignal` (`discussion_publication_signal.rs`). Found by `rg` over both test trees for
`AnchorMatches`, `DiscussionAnchorMatch`, `forPage`, `DiscussionReparser`, `ReparseOutcome`, `ReparseRootResult`,
`reparseOne`, `reparseRoot`, `settle(`, `withRowsWrite`, `reparser(`, `DiscussionPublicationSignal`, `rootSynced(`, and
the counters `hits`, `computations` and `pageReads`, then each hit read for whether an assertion is on this unit's
output. The native tree has one hit.

The detailed rows below complement the earlier coverage in the
first table (the DiscussionAnchorMatchesTest and DiscussionCancellationTest rows), "IdResolution, AmbiguousPageId and
DiscussionReadFailed", "Round 6 U1b", "DiscussionFullReads and SyncedDiscussionIndex", "Round 6 U2 DiscussionReads",
"Round 6 U4" and "Round 6 U7". Their real-adapter and testkit blockers still stand. Rows that say "same as above" or "same blockers"
inherit those blockers.
The two first-table and IdResolution rows for tests this unit ports now name the Rust test.

`DiscussionWorld` (T2) is built over `DiscussionDb`, `JdbcDiscussionRows` and `LocalDiscussionStore`; the anchor world
of DiscussionAnchorMatchesTest and the reparse fixture of DiscussionReparseInterleavingTest (`withReparseFixture`) use the
same three adapters directly, so they are T2 too. Where a Rust-only test runs a row's flow over the in-crate fakes, the
row names it; those are extra tests with other inputs, not ports.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/DiscussionAnchorMatchesTest.kt | a non scope root is refused by the anchor matcher | `anchor_matches::tests::a_non_scope_root_is_refused_by_the_anchor_matcher` | ported. The anchor world's adapters are built but never called before the refusal, so fakes stand in. Kotlin's IllegalArgumentException is a panic with the same message (no caller catches it; `in_scope` in `anchor_matches.rs`) |
| domain/service/DiscussionAnchorMatchesTest.kt | a failed marker read in a match throws | `anchor_matches::tests::a_failed_marker_read_in_a_match_throws` | ported. The row is the one publish derives for a quote marker; the store answers `EntriesRead.Failed("marker failed")` as the Kotlin override does, and the real rows hold no cached match, as the fake's do. Same message |
| domain/service/DiscussionAnchorMatchesTest.kt | absent incomplete and unreadable marker reads are omitted | `anchor_matches::tests::absent_incomplete_and_unreadable_marker_reads_are_omitted` | ported, the same three store answers (`Absent`, an empty `Present`, `Symlinked("comment.md")`) over the same derived row |
| domain/service/DiscussionAnchorMatchesTest.kt | a computed match carries actual bytes hash rather than the stale index hash | deferred | T2. Over fakes, with the same bytes: `anchor_matches::tests::a_miss_carries_the_hash_of_the_bytes_it_read_and_the_next_call_hits_the_cache` |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache hit reuses its match without reading page bytes | deferred | T2. Over fakes, the same `Exact(2, 7)`, hits 1 and computations 0: `anchor_matches::tests::a_cache_hit_answers_the_stored_match_without_the_page_or_the_marker` |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache read failure enters unsynced and still serves the file backed match | deferred | T2 and `DbFaults`. Over fakes: `anchor_matches::tests::a_cache_read_failure_unsyncs_the_root_with_its_text_and_still_serves_the_file_match`, which also pins the stored cause `discussion persistence failed` (D3 rule 8) |
| domain/service/DiscussionAnchorMatchesTest.kt | an already unsynced root skips anchor cache reads | deferred | T2. Over fakes: `anchor_matches::tests::an_unsynced_root_skips_the_cache_and_serves_the_file_match` |
| domain/service/DiscussionAnchorMatchesTest.kt | a new comment keeps the cached match | deferred | T2; the writer is ported. No Rust-only counterpart: the assertion is that the writer's publish keeps the real rows' match cache |
| domain/service/DiscussionAnchorMatchesTest.kt | a reattach on an unchanged page recomputes | deferred | T2; the writer is ported. No Rust-only counterpart, as above |
| domain/service/DiscussionAnchorMatchesTest.kt | a page edit invalidates | deferred | T2. Over fakes, with the same bytes and the same `Moved(10, 15)`: `anchor_matches::tests::a_new_page_hash_misses_the_cache_and_stores_the_new_match` |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache miss matches once and stores the marker hash | deferred | T2. Over fakes: `anchor_matches::tests::a_changed_marker_misses_and_stores_the_version_it_matched` |
| domain/service/DiscussionAnchorMatchesTest.kt | a cache store failure still serves the computed match | deferred | T2. Over fakes: `anchor_matches::tests::a_cache_write_failure_unsyncs_the_root_with_its_text_and_still_serves_the_match`. Its WARN log assertion is not reproduced: the crate has no log capture |
| domain/service/AnchorPrecomputeTest.kt | a precompute stores the hash of the marker it matched | deferred | T1 and T2; `AnchorMatches` no longer blocks its last assertion (`forPage` served from the cache) |
| domain/service/AnchorPrecomputeTest.kt | a superseded snapshot is pre-computed on the next signal | deferred | T1 and T2; `DiscussionPublicationSignal` no longer blocks it. The forwarding: `discussion_publication_signal::tests::an_attached_signal_forwards_each_call_and_only_schedules` |
| domain/service/AnchorPrecomputeTest.kt | a page change precomputes every quote discussion on it | deferred | T1 and T2; the signal no longer blocks it |
| domain/service/AnchorPrecomputeTest.kt | a publication revisits an unchanged page | deferred | T1 and T2; the signal no longer blocks it |
| domain/service/IndexBuilderReindexTargetedTest.kt | a page save precomputes that page with watcher events disabled | deferred | its ReindexHarness adapters (T1) and the discussion adapters (T2); the signal no longer blocks it |
| frameworks/koin/DiscussionModuleTest.kt | the discussion listeners are one registered instance | deferred | the composition root (`plainbase-cli`). One `Arc<DiscussionPublicationSignal>` coerces to both `Arc<dyn PublicationListener>` and `Arc<dyn PageReindexListener>` |
| frameworks/koin/DiscussionModuleTest.kt | real discussion module scope excludes disabled local roots from store sync and reparser | deferred | the composition root and `LocalDiscussionStore`. The reparser's refusal: `discussion_reparser::tests::a_root_outside_the_scope_is_refused_by_every_entry_point_before_any_call` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a re-parse reads under the row lock | deferred | T2 (asserts `DiscussionDb.writeLock.isHeldByCurrentThread`). Over fakes, with the permit order too: `discussion_reparser::tests::a_re_parse_stamps_and_reads_under_the_write_lock_and_the_read_under_the_permit` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a present pass two probe is never a delete | deferred | T2. Over fakes, with the same answers: `discussion_reparser::tests::a_row_whose_directory_is_present_is_never_settled_by_the_row_pass` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a stamp failure in a rescan settles the id | deferred | T2. Over fakes, with the same answers, 3 stamp calls and reason `stat failed`: `discussion_reparser::tests::a_stamp_failure_in_a_rescan_settles_the_id_into_a_failed_row`. The kept page id is the JDBC writer's |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a stamp taken before the read never hides a later change | deferred | T2. Over fakes: `discussion_reparser::tests::a_stamp_that_changes_during_the_read_is_not_stored` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a comment added during the read invalidates the row stamp before it is deleted | deferred | T2. The stamp half: `discussion_reparser::tests::a_stamp_that_changes_during_the_read_is_not_stored` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a concurrent comment write between failed reads wins before failure publish | deferred | T2; the writer is ported. That `settle` takes the write lock twice: `discussion_reparser::tests::settle_records_a_second_failure_as_a_failed_row` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a mid create read writes incomplete then ends ok | deferred | T2. The incomplete half: `discussion_reparser::tests::a_re_parse_stamps_and_reads_under_the_write_lock_and_the_read_under_the_permit` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a comment created and deleted within one directory timestamp tick is corrected by the next rescan | deferred | T2. The racy-stamp rescan: `discussion_reparser::tests::a_racy_stamp_is_settled_even_when_the_row_holds_it` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a rescan reparses only discussions whose stamp changed | deferred | T2 (`DiscussionWorld` and its real adapters). Over fakes: `discussion_reparser::tests::a_rescan_skips_a_discussion_whose_stored_stamp_is_current_and_settles_the_rest` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | strict recovery re-reads every id and never trusts stamps | deferred | the executor and T2. Over fakes: `discussion_reparser::tests::a_strict_rescan_settles_every_discussion_without_reading_its_row` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a racy stamp is stored null and re-parsed on the next rescan | deferred | the executor and T2. Over fakes: `discussion_reparser::tests::a_racy_stamp_is_settled_even_when_the_row_holds_it` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | one unreadable discussion is isolated as failed | deferred | the executor and T2. Its ERROR-log-once-per-id assertion is not reproduced (no log capture). The failed row: `discussion_reparser::tests::settle_records_a_second_failure_as_a_failed_row` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a re-parse racing a comment write never outlives the write | deferred | the executor and T2. The lock order: `discussion_reparser::tests::a_re_parse_stamps_and_reads_under_the_write_lock_and_the_read_under_the_permit` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | closing a blocked reparse cancels it without changing the healthy row | deviation | a Rust close lets the current reparse finish; Kotlin cuts it at the permit, so this interrupt case is not ported |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a discussions entry insert failure keeps recovery unsynced | deferred | the executor, `DbFaults` and T2. That a persistence failure inside `reparse_root` is a `Failed` result, not rethrown: `discussion_reparser::tests::a_persistence_failure_inside_reparse_root_is_a_failed_result` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a root lost during a re-parse changes no row | deferred | the executor and T2. Over fakes: `discussion_reparser::tests::a_lost_root_in_the_visitor_or_the_walk_leaves_reparse_root` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a symlinked discussion stamps stably and reparses once across two rescans | deferred | the executor and T2 |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a re-parse during a refused commit is corrected by the concurrent write | deferred | the executor and T2 |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed row heals on the next tick | deferred | the executor and T2 |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a directory recreated before the lock is never deleted | deferred | the executor and T2. The row pass's probe-then-settle: `discussion_reparser::tests::a_row_whose_directory_is_gone_is_settled_by_the_row_pass` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a symlinked collection enters cause symlink at runtime | deferred | the executor and `LocalDiscussionStore` (T2). The `symlink` result: `discussion_reparser::tests::a_symlinked_or_failed_walk_is_a_failed_result_and_skips_the_row_pass` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a recorded failed row does not reset recovery backoff | deferred | the executor and T2. That a `failed` row is not a successful apply: `discussion_reparser::tests::settle_records_a_second_failure_as_a_failed_row` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | an apply during a root rescan resets the backoff | deferred | the executor and T2. `Complete { applied: true }`: `discussion_reparser::tests::a_rescan_skips_a_discussion_whose_stored_stamp_is_current_and_settles_the_rest` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed row found during the root visit keeps recovery backoff | deferred | the executor and T2. `Complete { applied: false }` after a failed settle: `discussion_reparser::tests::a_stamp_failure_in_a_rescan_settles_the_id_into_a_failed_row` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed row found in the saved row pass keeps recovery backoff | deferred | the executor and T2 |
| frameworks/discussion/DiscussionReadPermitLifetimeTest.kt | a detail read waits while the reparser holds raw entries through its final stamp | deferred | T2. That the second stamp is taken inside the permit: `discussion_reparser::tests::a_re_parse_stamps_and_reads_under_the_write_lock_and_the_read_under_the_permit` |
| frameworks/discussion/DiscussionCancellationTest.kt | interrupted anchor marker permit stops before cache work | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionReadsTest.kt | indexed detail trusts prior unselected validity until reparse but detects selected corruption | deferred | T2. Its subject is `DiscussionReads`; the row it reads after `reparseOne` is this unit's |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a malformed file becomes unreadable | deferred | T2. Asserts the row `settle` wrote (`unreadable`, `bad_value:...`) |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | incomplete is listed on the root and never on the page | deferred | T2. Asserts the `incomplete` row `settle` wrote, through `DiscussionReads` |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | an in-place edit inside a folder converges within one rescan period | deferred | T2 and the discussion watcher. Asserts the stamp `settle` stored is not racy before the watcher part |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder moved into the collection appears and a deleted one disappears within 5 s | deferred | the discussion watcher (`plainbase-fs`), T2 (`DiscussionWorld` and its real adapters). Linux only. The reparser runs inside the executor (`withFreshnessHarness`, :265-266); the asserted row states are the ones it writes |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder made with mkdir then written converges within 5 s | deferred | as above. Asserts `incomplete`, then `ok` with comment count 1 |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder copied marker first then comments later converges within 5 s | deferred | as above. Asserts comment count 3 and state `ok` |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a recreated discussions folder is watched again before its scan | deferred | as above. Its event-order assertion is the watcher's; the final `ok` row is the reparser's |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a rename out of the collection removes the row | deferred | as above. The row pass's delete: `discussion_reparser::tests::a_row_whose_directory_is_gone_is_settled_by_the_row_pass` |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | twenty rounds of create comment and resolve stay fresh | deferred | the executor, `DiscussionWorld` (T2) and the watcher harness. Asserts fresh reads after the executor's queued re-parses run |
| frameworks/ktor/DiscussionRoutesTest.kt | page root and detail cursors preserve immediate visibility and preview ranges | deferred | the REST harness (T3) and T2 (the projection is `discussion_read_projection.rs`). Asserts the quote's `range` equals the preview's bytes and its `range_content_hash` is the page hash (:1180-1187), and that page-level rows carry a null `range_content_hash` (:1181), all from `for_page`. Over fakes: `anchor_matches::tests::a_stored_match_is_written_under_the_write_lock_with_the_marker_version_and_page_hash` and `page_level_rows_match_without_the_page_and_other_rows_are_skipped` |
| frameworks/ktor/DiscussionRoutesTest.kt | real HTTP writes publish immediately and preserve mutation nulls | deferred | the REST harness (T3) and T2 (the projection is `discussion_read_projection.rs`). Its list and detail goldens (:820-827) hold a page-level discussion, whose null range comes from `for_page`'s page-level arm |
| frameworks/discussion/DiscussionWireGoldenTest.kt | actual failed reparse and degraded file failure expose one stable wire reason | deferred | T2; the projection is `discussion_read_projection.rs`. The `failed` row `settle` writes: `discussion_reparser::tests::settle_records_a_second_failure_as_a_failed_row` |
| frameworks/discussion/DiscussionWireGoldenTest.kt | page-level list and detail preserve null wire fields and raw Markdown safety | deferred | T2 (the projection is `discussion_read_projection.rs`). Page-level rows answer `PageLevel` without page bytes: `anchor_matches::tests::page_level_rows_match_without_the_page_and_other_rows_are_skipped` |
| frameworks/discussion/DiscussionWireGoldenTest.kt | quote matching reads a page once on miss and zero times on cache hit | deferred | T2 (the projection is `discussion_read_projection.rs`). Over fakes: `anchor_matches::tests::a_miss_carries_the_hash_of_the_bytes_it_read_and_the_next_call_hits_the_cache` |
| frameworks/discussion/DiscussionWireGoldenTest.kt | matching states project bounded ranges candidates placement and nulls | deferred | T2 (the projection is `discussion_read_projection.rs`). Cached matches are served as stored: `anchor_matches::tests::a_cache_hit_answers_the_stored_match_without_the_page_or_the_marker` |
| frameworks/discussion/DiscussionWireGoldenTest.kt | missing anchor matches from absent and incomplete markers use a truthful public reason | deferred | T2 (the projection is `discussion_read_projection.rs`). The omitted matches: `anchor_matches::tests::absent_incomplete_and_unreadable_marker_reads_are_omitted` |
| frameworks/discussion/DiscussionPageSupplierCacheTest.kt | should reload an evicted page and cache a match under its fresh byte hash | deferred | `LocalContentStore` (T1) and T2 (the projection is `discussion_read_projection.rs`). The stored page hash: `anchor_matches::tests::a_stored_match_is_written_under_the_write_lock_with_the_marker_version_and_page_hash` |
| frameworks/discussion/DiscussionPageSupplierCacheTest.kt | should keep the loaded page when an intervening quote uses a persistent match | deferred | T1 and T2 (the projection is `discussion_read_projection.rs`) |
| frameworks/discussion/DiscussionPageSupplierCacheTest.kt | should propagate a replacement read failure | deferred | T1 and T2 (the projection is `discussion_read_projection.rs`). A failed `bytes` leaves `for_page`: `anchor_matches::tests::a_failed_page_read_is_returned_after_the_page_read_is_counted`. Kotlin's `shouldBe failure` checks the IOException's identity; here it would be the projection's `ServiceError` |
| frameworks/discussion/DiscussionHeapProbeTest.kt | maximum-size indexed detail retains one selected comment | deferred | T2. Its `reparseOne ... shouldBeInstanceOf<Applied>` is setup for a `DiscussionReads` heap assertion |
| frameworks/discussion/DiscussionHeapProbeTest.kt | local profile heap probe | deferred | environment-gated; T2. Asserts `reparseOne` gives `Applied("ok")` (:208-209) and drives `forPage`, then measures heap |
| frameworks/discussion/DiscussionConfigRestartNativeTest.kt (native) | disable boot preserves authoritative bytes and history and reenable reparses and writes | deferred | `DiscussionBoot` (not ported), `LocalDiscussionStore` and the discussion DB (T2), in the native image |
| frameworks/discussion/DiscussionBootTest.kt | deleting discussions db loses nothing | deferred | `DiscussionBoot` (not ported) builds the reparser (:741); T2 |
| frameworks/discussion/DiscussionBootTest.kt | a removed root's rows are dropped by the boot truncate | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a complete entry converges when its sibling is incomplete | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a boot step failure unsyncs only that root | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | an interrupted reparse stops boot without marking the root unsynced | not applicable | no cancellation input in Rust: nothing interrupts threads |
| frameworks/discussion/DiscussionBootTest.kt | a symlinked collection is unsynced across delete and restart | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | an unreadable discussion at boot is failed and the root is synced | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a failing commit at boot skips only that discussion | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a database that cannot open refuses to serve | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | boot removes only empty discussion directories | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | boot sweeps only aged temps | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | an unavailable root at boot is unsynced and never an empty listing | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a root found corpus missing after boot never serves an empty listing | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | an uncommitted discussion is committed at boot | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | an ignored discussion file converges | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a staged-only difference converges | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a planted clean filter never runs | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a tracked file missing from the worktree is never committed as a deletion | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a noop history root is not swept | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a tombstone head does not track is kept | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | an unknown git answer keeps the tombstone | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | an unverifiable head skips the sweep | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a fresh repo crash converges at boot | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a tombstone whose purge never committed is restored | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | a tombstone is kept when HEAD has a different blob for its path | deferred | as above |
| frameworks/discussion/DiscussionBootTest.kt | disabled and all-disabled boot skip per-root stores and history while global rows truncate | deferred | as above |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `AnchorMatches.kt`, `DiscussionPublicationSignal.kt` and `DiscussionReparser.kt` (:4410-4416). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `DiscussionAnchorMatch`, `AnchorMatches` and its companion, `DiscussionPublicationSignal`, `ReparseOutcome` with its two subtypes, `ReparseRootResult` with its two subtypes, and `DiscussionReparser` with its companion (:4502-4535). Checks the Kotlin source tree, not behavior |

Left out, read and judged to use these types only as fixtures for another subject:

- DiscussionReparseInterleavingTest's executor-scheduling tests, whose assertions are on the executor's delays, tokens
  and recovery slot (the ported `DiscussionReparseExecutor`): "root rescans are single flight with one dirty rerun",
  "events past the id bound leave a bounded alarm queue while the worker is blocked", "pending delayed checks past the
  bound collapse to one root check", "an id added late waits for its own delayed check", "a repeat event moves that
  id's delayed check", "a failed recovery schedule can be armed by a later enter", "a failed immediate schedule can be
  retried for one id and a root", "a recovery timer that fires during scheduling is re-posted", "folder events schedule
  delayed checks for each discussion id", "a failed recovery retries with backoff then clears", "an enter after a
  successful clear is never lost", "after recovery clears then becomes unsynced, the next delay is the base delay",
  "afterClear is skipped when a newer generation prevents clear", "a run that finds the root already synced resets the
  backoff", "a sticky unavailable root is not polled". Also "a tree replaced by a blank directory at runtime is root
  unavailable" and "discussion probes never break the observation epoch", whose subject is `LocalDiscussionStore`.
- DiscussionWireGoldenTest.kt "incomplete and failed rows retain required null fields in root listing" (:151) and
  "fresh unselected symlink masks a synced ok detail row" (:388): `AnchorMatches` is handed to the projection, but the
  first lists only an `incomplete` and a `failed` row over an empty snapshot, and the second's one discussion reads as
  `unreadable`, so no `ok` row reaches `forPage`. ("orphaned and unavailable rows keep page identity without a live
  range" (:337) passes a mock in its place and is not a hit.)
- The harnesses `DiscussionWorld.kt` (`reparser()`, :113), `McpDiscussionFixture.kt` (:123) and `DiscussionRoutesTest.kt`'s
  projection wiring (:131), which hand `AnchorMatches` or the reparser to route and MCP subjects (T3). The two
  DiscussionRoutesTest tests that assert `for_page`'s ranges or page-level nulls have rows in the table above; the MCP
  discussion tests assert no range or placement field.

Rust-only tests in this unit (no Kotlin counterpart, or the counterpart named above). Each D3 site and `Err` path has one;
the ones marked "seen red" failed under the named mutation and passed once it was restored:

- `anchor_matches.rs` (18 tests): the three ported tests above; the seven DiscussionAnchorMatchesTest flow tests named
  in the table; plus
  `after_a_cache_failure_the_later_rows_skip_the_cache` (the per-row `isUnsynced`), `a_busy_write_lock_skips_the_cache_write_and_keeps_the_root_synced`
  (`try_writing` gives `Ok(None)`), `a_symlinked_marker_fails_the_match_and_a_symlinked_comment_is_omitted` (:126-130),
  `a_marker_store_failure_keeps_a_lost_root_and_makes_the_rest_a_read_failure` (:107-112, no cause kept),
  `a_failed_page_read_is_returned_after_the_page_read_is_counted`, `page_level_rows_match_without_the_page_and_other_rows_are_skipped`,
  `a_stored_match_is_written_under_the_write_lock_with_the_marker_version_and_page_hash` and
  `a_counter_wraps_like_a_kotlin_int` (hazard 14)
- `discussion_reparser.rs` (27 tests): one per catch arm of `reparseLocked` (:140-148), `reparseOne` (:37-45), the visitor's
  stamp catch (:78-88) and `reparseRoot` (:108-116); `settle`'s first-applied, retry, second-failure and failed-write paths;
  the scope refusal from all three entry points; the walk results (:92-95); the row pass's probe, settle and 500-id paging
  (:97-106); `with_rows_write`; and one assertion per `From` (D3 rule 4). `a_visitor_failure_stops_the_walk_and_skips_the_row_pass`
  (the `DiscussionStore::visit` carry-forward) was seen red, with
  `a_persistence_failure_inside_reparse_root_is_a_failed_result` and `a_lost_root_in_the_visitor_or_the_walk_leaves_reparse_root`,
  when the kept visitor failure was ignored after the visit
- `discussion_publication_signal.rs`: `an_unattached_signal_drops_every_call`,
  `an_attached_signal_forwards_each_call_and_only_schedules` (each call reaches a real `AnchorPrecompute` and only arms its
  alarm; only `root_synced` reads the current index) and `attach_replaces_the_earlier_precompute`. The forwarding test was
  seen red (`[false]` for `[true]`) when `reindexed` held the signal's read guard across the forwarded call

## Round 7 ReadFacade

Found by `rg -l "ReadFacade|PermalinkResolution|AssetReadOutcome"` over the Kotlin test tree, then by `rg` for the facade's
method names (`pageById`, `pageByUrlPath`, `pageHtml`, `validateLinks`, `pageMetadata`, `browseTarget`,
`resolveRootContentRedirect`, `permalink`, `permalinkAt`, `assetRead`, `gitEnabled`, `currentSnapshot`, `preview`, `tree`,
`history`, `diff`, `search`) on the receivers that hold a `ReadFacade`. Each hit was read for whether the assertion is on this
unit's output. No Kotlin test exercises this unit alone, so every row is deferred or not applicable. Left out as fixtures for
another subject: `frameworks/mcp/McpFacadeIdentityTest.kt`. Its recording factory checks that the MCP server receives the same
guarded `read` instance (:167), and its tests assert MCP identity and the 401 path; no assertion reads a value this trait
returns. No test in `server/src/test` or `server/src/nativeTest` calls `history`, `diff` or `search` on a `ReadFacade`
receiver: those reads reach the trait only through HTTP or MCP, and the history and diff ones are the `HistoryRoutesTest.kt`
and `MultiRootRuntimeTest.kt` rows of this ledger. `nativeTest` names none of the three types. Comment-only mentions with no test: `ForeverApiGoldenSuite.kt` (:173), `RestHarness.kt` (:106) and
`AmbiguousIdMap.kt` (:158). The `preview`, `tree` and `history` calls in the CLI, protocol and
`WriteGoldenTest.kt` files are on other types (`DiscussionRequestParser`, the CLI fixtures, the response helper), and the
`preview` calls in `GuardedDiscussionFacadeTest.kt` are on the discussion facade.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/ProposalContentPolicyTest.kt | hidden live and retired content stays an ordinary REST miss, including assets | deferred | The guarded permalink methods are ported. The full case still needs `IndexHarness`, the REST harness for the page, permalink and asset routes, and `GuardedReadFacade::asset_read` (guard-read). Asserts `permalink` and `permalinkAt` return `Unknown` for a hidden page (:119, :120) |
| frameworks/ktor/ProposalContentPolicyTest.kt | hidden proposals disclose nothing and remain pending until the target is re-included | deferred | The guarded page reads, save path and proposal facade are ported. The full case still needs `IndexHarness` and the REST harness. Asserts `pageById` (:163, :164), `permalink` and `permalinkAt` (:165, :166), `resolveRootContentRedirect` (:167) and `pageByUrlPath` (:168) answer null or `Unknown` for a hidden page |
| frameworks/ktor/GuardedApplicationFactoryTest.kt | the returned graph keeps the supplied holders | deferred | The guarded page read is ported. The case still needs `IndexHarness` and `GuardedTestGraph` to wire the supplied holders. Its `pageById` (:66) checks that the returned graph can reach the guarded implementation, not this trait's contract |
| frameworks/ktor/GuardedApplicationFactoryTest.kt | a known page refuses after the supplied root becomes unavailable | deferred | The guarded page read is ported. The case still needs `IndexHarness` and `GuardedTestGraph` to share the supplied availability holder with the facade. Asserts `pageById` throws `RootUnavailable` naming the root (:82, :83), the availability rule of this trait |
| frameworks/ktor/MarkdownRouteTest.kt | a permalink loser maps a second-read ambiguity to permalink 300 links | not applicable | a relaxed mock of `ReadFacade` feeds `permalink` and `pageById` (:170, :171). The assertions are the route's 300 status, `Link` headers and `ambiguous_page_id` body, so the subject is `PermalinkRoute`, not this unit |
| frameworks/ktor/MarkdownRouteTest.kt | a permalink loser second-read miss and outage remain structured | not applicable | same mock: `pageById` answers `null` (404) or throws `RootUnavailable` (503) (:207, :209). The subject is the route's status mapping |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | compares the Kotlin service tree against `EXPECTED_SERVICE_PATHS`, which names `ReadFacade.kt`. A scanner test; no behavior of this unit |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | compares the declared types against `EXPECTED_SERVICE_DECLARATIONS`, which names `ReadFacade`, `PermalinkResolution` and `AssetReadOutcome` with their subtypes. A scanner test |
| domain/service/IndexCollaboratorAuthorityTest.kt | loadability and source ownership cross-check | not applicable | cross-checks declaration ownership against the same inventory (:2309). A scanner test |
| ChokePointArchitectureTest.kt | the scan sees every expected file in every registered root | not applicable | a source scan of the expected file list for every root. It names neither `ReadFacade.kt` nor `GuardedReadFacade.kt`, so it tests no output of this unit |
| ChokePointArchitectureTest.kt | no route-facing source references a raw mutator type, facade impl, or grant mint | not applicable | a source scan that forbids the impl name `GuardedReadFacade` (:91) in route sources, alongside the mutator and grant tokens. It tests the Kotlin route tree, not this unit's output |

### Rust-only tests for this unit

- `read_facade::tests::read_facade_is_object_safe_and_thread_safe`: the trait is object-safe and `Send + Sync`, as the
  sibling facades are.
- `read_facade::tests::asset_read_outcome_found_is_equal_by_content_and_unequal_for_different_bytes` (hazard 13,
  ReadFacade.kt:226): two `Found` values with equal bytes are equal, different bytes are unequal, and `Found` is not
  `IndexedButMissing`.

## Round 7 DiscussionReparseExecutor

This unit adds `DiscussionReparseExecutor`, `DiscussionReparseExecutorPorts` and `ClearHook`
(`discussion_reparse_executor.rs`). Found by `rg` over both test trees for `DiscussionReparseExecutor`, `executor(`,
`discussionChanged`, `collectionChanged`, `sinkFor`, `MAX_PENDING_ONES`, `DEFAULT_CHECK_DELAY` and `DEFAULT_RECOVERY`,
then each hit read for whether an assertion is on the executor's output. The native tree's one hit is a recording sink
(below).

Every executor test runs over `DiscussionWorld` or `withReparseFixture`, both built on `DiscussionDb`,
`JdbcDiscussionRows` and `LocalDiscussionStore` (T2), so none ports. Where a Rust-only test runs a row's flow over the
in-crate fakes (`TestAlarm`, after Kotlin's `ManualDiscussionAlarm`: it shares World's logical monotonic clock, queues
each action and advances to its due time before running it with the alarm lock released; a scripted `Store`; a
recording `Rows`), the row names it; those are extra tests with other inputs, not ports. All tests named below are in
`discussion_reparse_executor::tests`. Rows
elsewhere in this file share the executor coverage below (the first table, "DiscussionFullReads
and SyncedDiscussionIndex", "Round 6 U2 DiscussionReads" and "Round 7 discussion internals"); their other blockers stand.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | closing a blocked reparse cancels it without changing the healthy row | deviation | a Rust close lets the current reparse finish; Kotlin cuts it at the permit, so this interrupt case is not ported |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a re-parse racing a comment write never outlives the write | deferred | T2. The lock order it leans on is the reparser's (see "Round 7 discussion internals") |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | one unreadable discussion is isolated as failed | deferred | T2; its ERROR-log-once assertion is not reproduced (no log capture). The drained `failed` row and `Synced(0)` over fakes: the first half of `a_failed_row_heals_on_the_next_tick` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | strict recovery re-reads every id and never trusts stamps | deferred | T2. The strict rescan: `discussion_reparser::tests::a_strict_rescan_settles_every_discussion_without_reading_its_row`; a recovery clears after a `Complete` rescan: `a_failed_recovery_retries_with_backoff_then_clears` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a discussions entry insert failure keeps recovery unsynced | deferred | `DbFaults` and T2 |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a root lost during a re-parse changes no row | deferred | T2. Over fakes: `a_root_lost_during_a_re_parse_changes_no_row` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a racy stamp is stored null and re-parsed on the next rescan | deferred | T2 (real directory stamps) |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a symlinked discussion stamps stably and reparses once across two rescans | deferred | T2 (a real symlink and its stamp) |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a re-parse during a refused commit is corrected by the concurrent write | deferred | T2; the writer is ported |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed row heals on the next tick | deferred | T2. Over fakes: `a_failed_row_heals_on_the_next_tick` (the fake's healed row is `incomplete` where Kotlin's is `ok`) |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a rescan reparses only discussions whose stamp changed | deferred | T2. The stamp rule: `discussion_reparser::tests::a_rescan_skips_a_discussion_whose_stored_stamp_is_current_and_settles_the_rest` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a directory recreated before the lock is never deleted | deferred | T2 |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a symlinked collection enters cause symlink at runtime | deferred | T2. Over fakes: `a_symlinked_collection_enters_cause_symlink_at_runtime` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | root rescans are single flight with one dirty rerun | deferred | T2. Over fakes, with the same blocked first visit, two changes during it and 2 visits: `root_rescans_are_single_flight_with_one_dirty_rerun` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | events past the id bound leave a bounded alarm queue while the worker is blocked | deferred | T2. Over fakes, the same 3,072 events and bound of 4: `events_past_the_id_bound_leave_a_bounded_alarm_queue_while_the_worker_is_blocked` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | pending delayed checks past the bound collapse to one root check | deferred | T2. Over fakes: `pending_delayed_checks_past_the_bound_collapse_to_one_root_check`. Both sides count exactly 50 ms; the fake's shared logical clock makes arming deterministic |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | an id added late waits for its own delayed check | deferred | T2. Over fakes, the same delays with logical clock advancement: `an_id_added_late_waits_for_its_own_delayed_check` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a repeat event moves that id's delayed check | deferred | T2. Over fakes: `a_repeat_event_moves_that_ids_delayed_check` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed recovery schedule can be armed by a later enter | deferred | `withReparseFixture` (T2), though its reparser is never called. Over fakes: `a_failed_recovery_schedule_can_be_armed_by_a_later_enter` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed immediate schedule can be retried for one id and a root | deferred | T2. Over fakes: `a_failed_immediate_schedule_can_be_retried_for_one_id_and_a_root` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a recovery timer that fires during scheduling is re-posted | deferred | T2. Over fakes: `a_recovery_timer_that_fires_during_scheduling_is_re_posted`. Kotlin's test alarm runs the 50 ms action inline; the Rust fake runs it on another thread and joins before `after` returns, matching the threaded-alarm interleaving when its worker finishes first. A real alarm may fire on another thread before returning but must never wait for the action. The fake may join only because the executor calls `after` outside its own lock |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a recorded failed row does not reset recovery backoff | deferred | T2. Over fakes, the same 2 full reads and last delay 200: `a_recorded_failed_row_does_not_reset_recovery_backoff` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | folder events schedule delayed checks for each discussion id | deferred | T2. Over fakes, the same reads 3 and 2 and no visit: `folder_events_schedule_delayed_checks_for_each_discussion_id` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed recovery retries with backoff then clears | deferred | T2. Over fakes, delays `[50, 100, 200]`: `a_failed_recovery_retries_with_backoff_then_clears` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | an enter after a successful clear is never lost | deferred | T2. Over fakes: `an_enter_after_a_successful_clear_is_never_lost`, which also shows `enter` from a clear hook takes no lock the run holds |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | after recovery clears then becomes unsynced, the next delay is the base delay | deferred | T2. Over fakes, two failed recoveries then a clear and re-entry give delays `[1000, 2000, 4000, 1000]`: `after_recovery_clears_then_becomes_unsynced_the_next_delay_is_the_base_delay` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | afterClear is skipped when a newer generation prevents clear | deferred | T2. Over fakes: `after_clear_is_skipped_when_a_newer_generation_prevents_clear` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a run that finds the root already synced resets the backoff | deferred | T2. Over fakes, two failed recoveries then an already-synced run and re-entry give delays `[1000, 2000, 4000, 1000]`: `a_run_that_finds_the_root_already_synced_resets_the_backoff` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | an apply during a root rescan resets the backoff | deferred | T2. Over fakes, the `incomplete` row and last delay 100: `an_apply_during_a_root_rescan_resets_the_backoff` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed row found during the root visit keeps recovery backoff | deferred | T2. Over fakes: `a_failed_row_found_during_the_root_visit_keeps_recovery_backoff` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a failed row found in the saved row pass keeps recovery backoff | deferred | T2. Over fakes: `a_failed_row_found_in_the_saved_row_pass_keeps_recovery_backoff` |
| frameworks/discussion/DiscussionReparseInterleavingTest.kt | a sticky unavailable root is not polled | deferred | T2. Over fakes: `a_sticky_unavailable_root_is_not_polled` |
| domain/service/DiscussionUnsyncedTest.kt | a comment write failure during running recovery keeps the root unsynced | deferred | `DbFaults` and T2; the writer is ported |
| domain/service/DiscussionUnsyncedTest.kt | enters during a pending timer start one recovery | deferred | T2. Over fakes, delays `[50]` and 1 visit: `enters_during_a_pending_timer_start_one_recovery`, which also shows the `enter` callback only schedules (no visit before the alarm runs) |
| domain/service/DiscussionUnsyncedTest.kt | a successful apply resets the recovery backoff | deferred | T2. Over fakes, the same delays, 1 read, 3 visits and last delay 100: `a_successful_apply_resets_the_recovery_backoff` (the fake's row is `incomplete` where Kotlin's is `ok`) |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder moved into the collection appears and a deleted one disappears within 5 s | deferred | `withFreshnessHarness` runs the executor behind the discussion watcher (`plainbase-fs`) on an `ExecutorAlarm` (`plainbase-lifecycle`); also T2 |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder made with mkdir then written converges within 5 s | deferred | as above |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder copied marker first then comments later converges within 5 s | deferred | as above |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a recreated discussions folder is watched again before its scan | deferred | as above |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | an in-place edit inside a folder converges within one rescan period | deferred | as above |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | a rename out of the collection removes the row | deferred | as above |
| frameworks/discussion/DiscussionWatchFreshnessTest.kt | twenty rounds of create comment and resolve stay fresh | deferred | the discussion watcher and T2 (its alarm is `DiscussionWorld`'s). Its `pendingImmediateCount shouldBe 1` after repeated `sinkFor(..).collectionChanged()`, over fakes: `a_sink_forwards_each_event_to_its_root` |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names `DiscussionReparseExecutor.kt` (:4416). Checks the Kotlin source tree, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `DiscussionReparseExecutor`, its `RootTaskState`, `RecoverySlot`, `RecoveryState` and companion (:4527-4530). Checks the Kotlin source tree, not behavior |

Left out, read and judged to use these types only as fixtures for another subject:

- The harness `DiscussionWorld.kt` (`executor()`, :120-134, and `ManualAlarm`).
- Recording `DiscussionWatchSink`s whose subject is the watcher: `DiscussionWatcherTest.kt` (:507-511) and the native
  `DiscussionWatcherNativeTest.kt` (:96-110).
- DiscussionWatchFreshnessTest.kt "a malformed file becomes unreadable" and "incomplete is listed on the root and never on
  the page": they build no executor (rows in "Round 7 discussion internals").

No private error enum is added: the bodies return `ServiceError`, and a caught panic becomes `ServiceError::Internal`
through `contained`, so D3 section 2's count of six split bodies is unchanged.

Rust-only tests in this unit (no Kotlin counterpart, or the counterpart named above). Each liveness reset and D3 site has
one; the ones marked "seen red" failed under the named mutation and passed once it was restored:

- the 24 flow tests named in the table
- `a_drain_re_parses_queued_ids_in_arrival_order` (hazard 3)
- `a_panicking_immediate_schedule_can_be_retried_for_one_id_and_a_root` (:139-165 with a panicking alarm). Seen red, with
  `a_failed_immediate_schedule_can_be_retried_for_one_id_and_a_root`, when the drain token was not released and, separately,
  when the pending root was not released; seen red, with the two below, when `alarm.after` ran without `catch_unwind`
- `a_failed_or_panicking_check_schedule_can_be_armed_by_the_next_event` (:317-327). Seen red when the check token was not
  released
- `a_panicking_recovery_schedule_can_be_armed_by_a_later_enter` (:404-425). Seen red, with
  `a_failed_recovery_schedule_can_be_armed_by_a_later_enter`, when a failed `after` left the slot pending
- `a_failed_re_post_can_be_armed_by_a_later_enter` (:427-437, a failed and a panicking alarm). Seen red when a failed
  re-post left the slot pending
- `a_panicking_unsynced_callback_still_resets_the_recovery_slot_and_then_leaves_the_run` (:471-479). The port's one
  deliberate divergence: Kotlin calls `finishRecovery` after the try, so a throwing catch arm leaves the slot running; the
  port resets it on every path. Seen red (slot still running, delays `[50]`) when the arms ran without `catch_unwind`
- `a_panic_in_a_root_rescan_unsyncs_the_root_and_releases_running` (:345-387)
- `a_panicking_unsynced_callback_still_releases_running_and_then_leaves_the_rescan` (:372, `finally` after a throwing catch
  arm). Seen red when the arms ran without `catch_unwind`
- `a_panic_in_a_drained_re_parse_unsyncs_the_root_keeps_the_id_and_ends_the_drain` (:218-233 and :171)
- `a_panicking_unsynced_callback_still_ends_the_drain_and_then_leaves_it` (:171). Seen red when the drain ran without
  `catch_unwind`
- `a_lost_root_during_a_drain_unsyncs_it_with_the_failure_text_and_keeps_the_id` (:222-225)
- `a_persistence_failure_unsyncs_the_root_with_its_text` (D3 rule 8: `discussion persistence failed`)
- `a_panic_in_a_delayed_check_unsyncs_the_root_with_its_text` (:331-343)
- `a_panic_in_recovery_is_counted_as_a_failure_and_rescheduled` (:454-479)
- `a_panicking_after_clear_hook_keeps_the_clear_and_reschedules_at_the_base_delay` (:461-463, `cleared` outlives a throw)
- `close_closes_the_alarm_once_contains_its_failure_and_drops_later_work` (:62-69, hazard 13)
- `a_root_outside_the_scope_is_refused_by_every_entry` (:502-504)
- `a_sink_forwards_each_event_to_its_root` (:54-60)
- `the_recovery_delay_doubles_from_the_base_to_the_cap` (:494-498, hazard 14)
- `contained_keeps_a_panic_text_and_falls_back_when_there_is_none`: Kotlin's `failure.message ?: fallback`
- `is_due_compares_by_difference_across_a_wrap` (:329, hazard 14)

The five panic-in-body tests above (root rescan, drained re-parse, delayed check, recovery, after-clear hook) and
`contained_keeps_a_panic_text_and_falls_back_when_there_is_none` were seen red when `contained` ran its body without
`catch_unwind`.

### Batch 1 Rust-only executor controls

`DiscussionReparseExecutorPorts::nano_time` is a Rust-only capturing callback seam, defaulting to the existing real
monotonic clock. Kotlin still has five default constructor parameters. World and TestAlarm share logical nanoseconds;
inter-event delays advance that clock, and `check_delays` counts exact equality. The threaded Race control covers
the scheduling window; Race waits only in this executor fake, never as a real Alarm contract.

| Rust test | What it checks over the in-crate fakes |
| --- | --- |
| `a_fractional_millisecond_remaining_rounds_up_to_the_exact_check_delay` | Advances 1 ns per executor clock read, pins the exact ceiling delay and actual immediate/delayed reads. |
| `an_unsynced_drain_replays_restored_ids_immediately_after_recovery` | An unsynced immediate drain restores ids; successful recovery posts immediate work that reads/applies both ids at 50 ms before the queued 3000 ms check. |
| `enqueue_one_after_close_neither_queues_nor_schedules` | Calls enqueue_one directly after close, observing queue and alarm state. |
| `start_one_drain_after_close_refuses_a_reserved_token` | Calls start_one_drain directly with a valid pre-close token, observing refusal without consuming it. |
| `take_one_batch_after_close_keeps_the_pending_batch` | Starts a drain before close, then calls take_one_batch directly, observing refusal and preserved ids. |

Each control above was seen red, then restored green: fractional delay under floor rounding; recovery with either
the unsynced restore or post-clear replay removed separately; enqueue, start and take with each close guard removed
alone. The recovery mutants reported no actual reads before the 3000 ms check; the close mutants exposed queued,
started or consumed work after close.

These tests validate domain decisions with fakes. They establish no future store, lifecycle or filesystem adapter behavior.
