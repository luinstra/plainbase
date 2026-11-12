# Ledger: domain/service

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/`, in any package, that exercises a
file of this unit.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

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
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | compares the service file list with the `EXPECTED_SERVICE_PATHS` fixture, which names `UnifiedDiff.kt`. Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | compares the top-level declarations found by the Kotlin source scanner with the `EXPECTED_SERVICE_DECLARATIONS` fixture. Checks the Kotlin source tree, not behavior |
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
| frameworks/ktor/ProposalRouteTest.kt | the happy propose(create) path stores a PENDING create proposal over an empty base | deferred | asserts `+# New` at :117. Needs `ProposalService`, the REST harness and `FrontmatterPatcher`, outside this unit. The extra test `unified_diff::tests::the_proposal_route_create_diff_over_an_empty_base_shows_the_new_heading` diffs the request body over the empty base; the route diffs that body after the minted `id:` block is inserted in front, which the asserted line does not depend on |
| frameworks/ktor/ProposalRouteTest.kt | §0.13(i) freeze-proof: the stored diff survives the live page converging on the proposed content | deferred | asserts `+Converged.` at :250 after the live page converges. The freeze itself needs `ProposalService` and the REST harness, outside this unit. Only the diff content is reproduced, on the same base and proposed bytes, by the extra test `unified_diff::tests::the_proposal_route_freeze_proof_edit_diff_shows_the_converged_line` |
| frameworks/ktor/ProposalRouteTest.kt | stale_base both branches: a matching base_hash succeeds; an UNPROVEN deletion is 503, a PROVEN one is stale_base | deferred | asserts `+Edited.` at :407. Needs `ProposalService`, the REST harness and the absence proofs, outside this unit. The assertion is reproduced on the same base and proposed bytes by the extra test `unified_diff::tests::the_proposal_route_stale_base_edit_diff_shows_the_edited_line` |
| frameworks/ktor/ProposalRouteTest.kt | BOM/CRLF in the source survives verbatim through the proposed_content BLOB (diff well-formed over it) | deferred | asserts `@@ -0,0` at :459, the empty-base header rule. Needs `ProposalService`, the REST harness and `FrontmatterPatcher`, outside this unit. The extra test `unified_diff::tests::the_proposal_route_bom_crlf_create_diff_has_an_empty_base_header` diffs the request body (BOM, CRLF) over the empty base; the route diffs that body after the minted `id:` block is inserted after the BOM, and any non-empty proposed side over an empty base gets the `@@ -0,0` header |
| frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt | MASTER: a COMMIT agent's identical PUT is a 200 direct commit IN-glob and a 202 degrade OUT-of-glob | deferred | asserts a non-empty `unified_diff` on the 202 degrade at :171. Needs the degrade path, `ProposalService` and the REST harness, outside this unit. The assertion is reproduced on the same base (`outDoc`) and proposed (`edited`) bytes by the extra test `unified_diff::tests::the_out_of_glob_degrade_edit_diff_is_not_empty` |
| UuidV7IdProviderTest.kt | mints canonical-shape version-7 ids (variant 10) | `uuid_v7_id_provider::tests::mints_canonical_shape_version_7_ids_variant_10` | ported, same character checks at indexes 14 and 19 |
| UuidV7IdProviderTest.kt | successive mints are distinct and time-ordered | `uuid_v7_id_provider::tests::successive_mints_are_distinct_and_time_ordered` | ported; the `<=` on the value text goes through `kt::cmp_utf16` |
| UuidV7ProposalIdProviderTest.kt | mints canonical-shape version-7 ids (variant 10) | `uuid_v7_proposal_id_provider::tests::mints_canonical_shape_version_7_ids_variant_10` | ported |
| UuidV7ProposalIdProviderTest.kt | successive mints are distinct and time-ordered | `uuid_v7_proposal_id_provider::tests::successive_mints_are_distinct_and_time_ordered` | ported |
| nativeTest/.../UuidV7DiscussionIdProviderNativeTest.kt | mints v7 ids with the RFC variant that parse back | `uuid_v7_discussion_id_provider::tests::mints_v7_ids_with_the_rfc_variant_that_parse_back` | ported, same assertions on both ids. The Kotlin native tier exists for `SecureRandom` under the image; the Rust test is already native code, but its randomness is getrandom read through the uuid crate, not a JDK provider |
| domain/discussion/DiscussionIdsTest.kt | the provider mints distinct valid ids | `uuid_v7_discussion_id_provider::tests::the_provider_mints_distinct_valid_ids` | ported, 1,000 of each kind, distinct by value and accepted by `of`. `ledger/domain/discussion.md` points this test and the native test above here |
| IndexCollaboratorAuthorityTest.kt | service-path inventory | not applicable | `EXPECTED_SERVICE_PATHS` also names the six id-provider files of the history-ids unit. Checks the Kotlin source tree, not behavior |
| IndexCollaboratorAuthorityTest.kt | service-declaration inventory | not applicable | `EXPECTED_SERVICE_DECLARATIONS` also names `IdProvider`, `ProposalIdProvider`, `DiscussionIdProvider` and the three `UuidV7*` classes. Checks the Kotlin source tree, not behavior |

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

## Test fixtures, not tests

`server/src/test/kotlin/com/plainbase/domain/service/TestIdProvider.kt` and `TestProposalIdProvider.kt` are deterministic fakes of
`IdProvider` and `ProposalIdProvider` (`01900000-0000-7000-8000-%012d` and `01900000-0000-7000-9000-%012d` from a counter starting at 1).
They have no tests of their own and are not ported here; the units whose tests use them port them with those tests. The Rust ports take
`&self`, so a fake needs interior mutability for its counter.
