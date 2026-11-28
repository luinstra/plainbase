# Ledger: plainbase-domain, package `page`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/page/<file>.rs`, written as `<file>::<test>`.

Ported in this unit: `Frontmatter`, `FrontmatterValue` (with `Scalar` and `StringList`), `FrontmatterBlock` (with
`Detection`, `Present` and `Absent`), `FrontmatterParser`, `Heading`, `PageId`, `ProposalId`, `Citation`. `PageIndexView` is
ported by the model-page unit and `PageIndex` by the page-index unit (sections below). The Kotlin stdlib behaviors `Uuid.parseOrNull` and
`Uuid.fromByteArray` live in `kt` (`kt::uuid_parse_or_null`, `kt::uuid_from_byte_array`) and are tested there.

A Rust identifier cannot start with a digit, so a Kotlin name starting with "16" gets a leading underscore.

## Citation

The conformance tests below check `Citation` through the HTTP response. The Rust `uri()` method derives its text from the
citation fields, and its three unit tests pin that text against the Kotlin format string
`plainbase://{root}/{page_id}["#"heading_id]"@"ref`. Their two expected URIs are also what the compiled Kotlin `Citation`
returns on the same inputs.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (deploy-guide) | `conformance::rest_golden::get_api_v1_pages_id_matches_the_frozen_golden_deploy_guide` | The 200 response matches `page-deploy-guide.json`, the independently recomputed hash, explicit null fields and the root-qualified citation grammar. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (index.md) | `conformance::rest_golden::get_api_v1_pages_id_matches_the_frozen_golden_index_md` | The 200 response matches `page-index.json`, including the URL and the `docs` segment and independently recomputed hash in the citation URI. Removing `docs/` from the received citation URI makes this case fail at whole-tree equality. |
| frameworks/ktor/RestGoldenTest.kt | an UPPERCASE {id} path parameter resolves to the same page; the response carries lowercase | `conformance::rest_golden::an_uppercase_id_path_parameter_resolves_to_the_same_page_the_response_carries_lowercase` | The uppercase UUID returns 200 with the complete deploy-guide golden and lowercase response ID. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/by-path/{path} returns the IDENTICAL shape and values as by-id | `conformance::rest_golden::get_api_v1_pages_by_path_path_returns_the_identical_shape_and_values_as_by_id` | Both routes return 200. The by-path result equals the by-ID result and the full deploy-guide golden. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id}/html matches the frozen golden (html markup itself is non-frozen) | `conformance::rest_golden::get_api_v1_pages_id_html_matches_the_frozen_golden_html_markup_itself_is_non_frozen` | The 200 response matches the HTML DTO golden after replacing its markup with the placeholder. The original markup supplies the pinned heading IDs, rooted page and asset links, and numeric source markers. |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen sentinel single-hit golden (score-normalized) | `search_golden::get_api_v1_search_matches_the_frozen_sentinel_single_hit_golden_score_normalized` | The frozen citation URI carries `#postmortems`, the seeded page ID, and the hash of the fixture bytes. |
| acceptance/ForeverApiGoldenSuite.kt | PB-REST-1: the REST snapshot corpus (8 frozen-shape tests) | `conformance::forever_api_golden_suite::pb_rest_1_the_rest_snapshot_corpus_8_frozen_shape_tests` | Re-executes the eight standalone REST golden cases and requires eight successful executions. |
| acceptance/ForeverApiGoldenSuite.kt | PB-SEARCH-1: the search snapshot corpus (5 frozen-shape tests, score-normalized) | deferred | `conformance::forever_api_golden_suite::pb_search_1_the_search_snapshot_corpus_5_frozen_shape_tests_score_normalized` selects the five standalone score-normalized search golden cases and requires five successes. The macOS sandbox denied the malformed-percent case's loopback bind. The coordinator owns the unsandboxed execution and closure. |
| frameworks/ktor/HistoryCitationTest.kt | GET /pages/{id} carries a normalized non-null commit in Git mode | plainbase-testkit `history_routes::get_pages_id_carries_a_normalized_non_null_commit_in_git_mode` | With the same seeded page and real Git repository, the top-level and citation `commit` fields are non-null lowercase 40- or 64-hex strings and normalize to `{{commit}}`. |
| frameworks/ktor/HistoryCitationTest.kt | a search hit carries a normalized non-null commit in Git mode | plainbase-testkit `history_routes::a_search_hit_carries_a_normalized_non_null_commit_in_git_mode` | The same `q=quagga` search returns at least one hit, and every hit's citation has a non-null lowercase 40- or 64-hex `commit` that normalizes to `{{commit}}`. |
| domain/service/SearchServiceTest.kt | display fields come from the snapshot: title, url, and the recomputed breadcrumb incl. skipped levels (§B7) | plainbase-testkit `search_index::display_fields_come_from_the_snapshot_title_url_and_the_recomputed_breadcrumb_incl_skipped_levels_b7` | Asserts the citation `uri` `plainbase://docs/{id}#wiring@{content hash}` of the real rebuilt page; see `ledger/domain/service.md`. Snapshot half: `search_service::tests::display_fields_come_from_the_snapshot_and_the_breadcrumb_skips_sibling_levels`. |

Left out: `frameworks/ktor/WireTypeGoldenTest.kt` builds the citation DTO with a literal `uri` string, so its subject is the
wire DTO, not `Citation`. `frameworks/ktor/SearchRouteShapeContract.kt` (:134) only checks that the hit's citation `uri` is a
JSON string, a wire-shape check.

Rust-only tests in this section (no Kotlin counterpart, pinning the Kotlin URI grammar):
`citation::tests::a_page_level_citation_has_no_fragment_and_the_hash_ref`,
`citation::tests::a_heading_citation_puts_the_slug_between_the_id_and_the_ref`,
`citation::tests::the_commit_and_the_path_are_not_part_of_the_uri`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/page/FrontmatterBlockTest.kt | valid block: opener, body region, and `---` closer are located by byte offset | frontmatter_block::valid_block_opener_body_region_and_closer_are_located_by_byte_offset | |
| domain/page/FrontmatterBlockTest.kt | `...` closer is accepted (§A3) | frontmatter_block::closer_is_accepted_a3 | |
| domain/page/FrontmatterBlockTest.kt | trailing-space opener (`--- `) is NOT a frontmatter opener | frontmatter_block::trailing_space_opener_is_not_a_frontmatter_opener | |
| domain/page/FrontmatterBlockTest.kt | no closing delimiter ⇒ no frontmatter (the `---` is a thematic break) | frontmatter_block::no_closing_delimiter_no_frontmatter_the_is_a_thematic_break | |
| domain/page/FrontmatterBlockTest.kt | BOM-prefixed opener is detected after byte 3 | frontmatter_block::bom_prefixed_opener_is_detected_after_byte_3 | |
| domain/page/FrontmatterBlockTest.kt | bare `---` at EOF (no terminator) is not an opener | frontmatter_block::bare_at_eof_no_terminator_is_not_an_opener | |
| domain/page/FrontmatterBlockTest.kt | empty block (`---` immediately followed by `---`) is a present, empty block | frontmatter_block::empty_block_immediately_followed_by_is_a_present_empty_block | |
| domain/page/FrontmatterBlockTest.kt | CRLF terminators are handled (opener and closer recognized) | frontmatter_block::crlf_terminators_are_handled_opener_and_closer_recognized | |
| domain/page/FrontmatterBlockTest.kt | empty file (0 bytes) is Absent with bodyStart 0 | frontmatter_block::empty_file_0_bytes_is_absent_with_body_start_0 | |
| domain/page/FrontmatterBlockTest.kt | only-frontmatter, closer at EOF with NO trailing newline → present, bodyStart == size | frontmatter_block::only_frontmatter_closer_at_eof_with_no_trailing_newline_present_body_start_size | |
| domain/page/FrontmatterBlockTest.kt | lone-CR line endings: opener and closer recognized, body after the CR closer | frontmatter_block::lone_cr_line_endings_opener_and_closer_recognized_body_after_the_cr_closer | |
| domain/page/PageIdTest.kt | canonical-shape v7 id parses and round-trips lowercase | page_id::canonical_shape_v7_id_parses_and_round_trips_lowercase | |
| domain/page/PageIdTest.kt | uppercase input parses to the same id and emits lowercase (§A4) | page_id::uppercase_input_parses_to_the_same_id_and_emits_lowercase_a4 | |
| domain/page/PageIdTest.kt | a well-formed v4 id is accepted as valid identity (version-agnostic, owner ruling) | page_id::a_well_formed_v4_id_is_accepted_as_valid_identity_version_agnostic_owner_ruling | |
| domain/page/PageIdTest.kt | a value UUID.fromString accepts but the canonical shape rejects is treated as absent (§A4) | page_id::a_value_uuid_from_string_accepts_but_the_canonical_shape_rejects_is_treated_as_absent_a4 | The `PageId.of("1-1-1-1-1")` assertion is ported. The Kotlin precondition `UUID.fromString("1-1-1-1-1")` probes the JDK's leniency, not Plainbase code, and has no Rust counterpart |
| domain/page/PageIdTest.kt | non-canonical shapes are rejected | page_id::non_canonical_shapes_are_rejected | |
| domain/page/PageIdTest.kt | 16-byte BLOB round-trip is the identity, msb\|\|lsb big-endian | page_id::_16_byte_blob_round_trip_is_the_identity_msb_lsb_big_endian | |
| domain/page/PageIdTest.kt | fromByteArray rejects a non-16-byte input | page_id::from_byte_array_rejects_a_non_16_byte_input | `from_byte_array` returns `Err(PageIdError::WrongByteCount)` instead of throwing. The message is checked by page_id::errors_carry_the_kotlin_messages and, for sizes 0, 4, 32, 33 and 40, by kt::uuid_from_byte_array_takes_16_bytes_and_carries_the_kotlin_message |
| domain/page/ProposalIdTest.kt | canonical v7 id parses and round-trips lowercase | proposal_id::canonical_v7_id_parses_and_round_trips_lowercase | |
| domain/page/ProposalIdTest.kt | uppercase input parses to the same id and emits lowercase | proposal_id::uppercase_input_parses_to_the_same_id_and_emits_lowercase | |
| domain/page/ProposalIdTest.kt | non-UUID text is null / require throws | proposal_id::non_uuid_text_is_null_require_throws | `require` returns `Err(ProposalIdError::InvalidUuid)` instead of throwing; proposal_id::errors_carry_the_kotlin_messages checks the Kotlin message |
| domain/page/ProposalIdTest.kt | 16-byte BLOB round-trip is the identity, msb\|\|lsb big-endian | proposal_id::_16_byte_blob_round_trip_is_the_identity_msb_lsb_big_endian | |
| domain/page/ProposalIdTest.kt | fromByteArray rejects a non-16-byte input | proposal_id::from_byte_array_rejects_a_non_16_byte_input | `from_byte_array` returns `Err(ProposalIdError::WrongByteCount)` instead of throwing |
| domain/root/RootNameIdOverlapTest.kt | the deterministic 32-hex overlap witness is rejected | `the_deterministic_32_hex_overlap_witness_is_rejected` | The Rust test in `plainbase-domain/src/root/root_name.rs` checks the same assertion as `domain/root.md:13`. Rejects the root name made of 32 lowercase a characters. The `PageId` half is `page_id::the_32_hex_overlap_witness_is_a_page_id`. |
| domain/root/RootNameIdOverlapTest.kt | every generated 32-hex page-id shape is rejected as a root name | `every_generated_32_hex_page_id_shape_is_rejected_as_a_root_name` | The Rust test in `plainbase-domain/src/root/root_name.rs` checks the same assertion as `domain/root.md:14`. Rejects generated lowercase 32-digit hexadecimal strings as root names. The `PageId` half is `page_id::every_generated_32_hex_string_is_a_page_id`. |
| domain/root/RootNameIdOverlapTest.kt | every accepted root name is rejected by the page-id parser | `every_accepted_root_name_is_rejected_by_the_page_id_parser` | The Rust test in `plainbase-domain/src/root/root_name.rs` checks the same assertion as `domain/root.md:15`. For printable ASCII strings of length 0 to 40, every accepted root name is rejected by the page ID parser. |
| domain/root/RootNameTest.kt | of never accepts a string the slug rule rejects (property) | `of_never_accepts_a_string_the_slug_rule_rejects_property` | The Rust test in `plainbase-domain/src/root/root_name.rs` checks the same assertion as `domain/root.md:11`. Checks root-name acceptance against the slug rule, length bounds and page ID exclusion on printable ASCII strings of length 0 to 40. |
| domain/root/RootNameTest.kt | of accepts every in-rule string (property over the slug alphabet) | `of_accepts_every_in_rule_string_property_over_the_slug_alphabet` | The Rust test in `plainbase-domain/src/root/root_name.rs` checks the same assertion as `domain/root.md:12`. Uses the same length and alphabet indices and checks that every generated non-page-ID slug is accepted with its original value. |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | a known UUID encodes to exactly its msb\|\|lsb big-endian 16 bytes | `page_id_column_adapter::tests::a_known_uuid_encodes_to_exactly_its_msb_lsb_big_endian_16_bytes` | The Rust test in `plainbase-store` checks the same assertion as `store/sqldelight.md:8`. The same UUID encodes to the exact 16 big-endian bytes through the column adapter. The `PageId` half is `page_id::a_known_uuid_is_exactly_its_msb_lsb_big_endian_16_bytes`. |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | encode equals msb\|\|lsb for arbitrary UUIDs and decode(encode) is the identity | `page_id_column_adapter::tests::encode_equals_msb_lsb_for_arbitrary_uuids_and_decode_encode_is_the_identity` | The Rust test in `plainbase-store` checks the same assertion as `store/sqldelight.md:9`. Two arbitrary signed 64-bit halves encode as their big-endian concatenation and decode to the original ID through the column adapter. The `PageId` half is `page_id::bytes_equal_msb_lsb_for_arbitrary_uuids_and_decode_is_the_inverse`. |
| domain/service/SectionSplitterPropertyTest.kt | §C2 scalar-or-list collapse: a scalar tags/aliases value reads as a one-item list | section_splitter::tests::c2_scalar_or_list_collapse_a_scalar_tags_aliases_value_reads_as_a_one_item_list | Ported on `SectionSplitter`, see service.md. The `Frontmatter.strings` half, with the Kotlin inputs, is frontmatter::a_scalar_tags_aliases_value_reads_as_a_one_item_list |
| frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter - the head is body content, no values parsed | `plainbase_markdown::renderer_tests::trailing_space_opener_is_not_frontmatter_the_head_is_body_content_no_values_parsed` | Original input and assertions retained through PulldownRenderer. Details in `ledger/markdown/markdown.md`. |
| frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | `plainbase_markdown::renderer_tests::closer_is_accepted_by_the_detector_and_values_still_parse` | Original input and assertions retained through PulldownRenderer. Details in `ledger/markdown/markdown.md`. |
| frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | `plainbase_markdown::renderer_tests::bom_prefixed_opener_is_detected_after_byte_3_and_frontmatter_is_recognized` | Original input and assertions retained through PulldownRenderer. Details in `ledger/markdown/markdown.md`. |

In the first FrontmatterBridgeTest row, the dash the Kotlin name uses is written as a hyphen.

Left out because they use these types only as fixtures or tools for a different subject:
- About 140 JVM test files that use `Frontmatter.EMPTY`, `PageId.require`, `ProposalId.of` or `Heading` as fixture
  values.
- Tests that run `FrontmatterBlock.detect` as an oracle: `domain/service/FrontmatterPatcherOracleTest.kt:84` checks
  patcher output. `frameworks/ktor/OkfDocumentInteropTest.kt:102` checks an authored dotted closer in the reader
  and raw-save suite tracked in `ledger/markdown/markdown.md`. `ReanchorGoldenTest.kt:47`, `SelectionResolverTest.kt:187-250`,
  `DiscussionCodecOracleTest.kt:87-187`, `SelectionResolverRenderedTest.kt:37` and `AdoptionPassTest.kt:855` (which
  take `bodyStart` or the block offsets as a reference value).
- `frameworks/markdown/FrontmatterExtractionTest.kt` covers the reader's value parsing, including subset enforcement,
  quotes, list shapes and duplicate keys. Its inner `--- x` test belongs with the reader because it documents a reader
  degradation. The composer round trip in plainbase-testkit asserts that the reader recovers the exact title and slug.
- Every file under `server/src/nativeTest/kotlin/` (searched; `SelectionResolverRenderedNativeTest.kt` uses
  `FrontmatterBlock.detect` only as a reference).

Rust tests with no Kotlin counterpart. Expected values come from running the compiled Kotlin (`FrontmatterBlock`) and
the Kotlin 2.4.20 stdlib (`Uuid.parseOrNull`, `Uuid.fromByteArray`, `Uuid.toString`) on the same inputs:
`frontmatter_block::offsets_count_bytes_not_utf16_units`, `frontmatter_block::detection_accessors_read_either_variant`,
`frontmatter_block::bom_edges`, `frontmatter_block::delimiter_line_edges`,
`frontmatter_block::lf_cr_is_two_line_ends_not_one`, `page_id::errors_carry_the_kotlin_messages`,
`proposal_id::shares_the_page_id_acceptance_set`, `proposal_id::errors_carry_the_kotlin_messages`,
`kt::uuid_parse_or_null_accepts_what_kotlin_accepts`,
`kt::uuid_from_byte_array_takes_16_bytes_and_carries_the_kotlin_message`. Property tests that restate the rule those
runs showed (not themselves run against Kotlin): `kt::uuid_parse_or_null_takes_a_one_character_substitution_iff_it_keeps_the_shape`,
`page_id::every_uuid_round_trips_through_both_text_forms_in_either_case`. The cross-package halves named in the table
above: `page_id::the_32_hex_overlap_witness_is_a_page_id`, `page_id::every_generated_32_hex_string_is_a_page_id`,
`page_id::a_known_uuid_is_exactly_its_msb_lsb_big_endian_16_bytes`,
`page_id::bytes_equal_msb_lsb_for_arbitrary_uuids_and_decode_is_the_inverse`,
`frontmatter::a_scalar_tags_aliases_value_reads_as_a_one_item_list`,
`frontmatter_block::the_bridge_inputs_split_where_the_reader_and_renderer_expect` (offsets from the compiled Kotlin
detector). Pinning behavior read from the Kotlin source:
`frontmatter::scalar_and_strings_read_scalar_or_list`,
`frontmatter::iteration_keeps_insertion_order_and_equality_ignores_it` (its order-insensitive equality was also
checked against the compiled Kotlin `Frontmatter`).

## Model-page unit: `PageIndexView`

`page/page_index_view.rs` ports `PageIndexView` and its nested `EntryKind` (`crate::page::EntryKind`). No Kotlin test
calls the trait's default methods on its own. The Rust file has one extra test, `page_index_view::default_methods_delegate_display_url_and_return_no_rescue_candidates`,
with no Kotlin counterpart. The tests that assert the output of a `PageIndexView` implementation exercise `PageIndex`'s
per-root view, so their rows are in the `PageIndex` section below (the two rows that stood here moved there). The model
ledger (`ledger/domain/model.md`) holds the rows whose subject is `WriteOutcome`, `LinkOutcome` or `PageLink`.

Left out: `domain/service/FixtureIndexStub.kt` is a helper that implements `PageIndexView` over a fixture path set. It is
not a test.

The Kotlin `PageIndexView` KDoc gives the contract for the Rust port: the default `caseInsensitiveMatches` is empty and
silently downgrades every rescue scan. The Kotlin KDoc says the rescue match is ASCII-only, while the Kotlin `PageIndex`
lowercases with the full Unicode mapping. The `PageIndex` port follows the code (`kt::lowercase`, the JDK mapping) and
leaves the trait doc as written; the disagreement itself is not resolved, and `page_index::the_rescue_folds_with_the_jdk_mapping_and_lists_pages_then_assets_then_directories`
pins the code's behavior (an `Ä` page is a rescue candidate for an `ä` probe).

## PageIndex

`page/page_index.rs` ports `RootSection`, `PageIndex` (with its private per-root `SectionView`), `IndexedPage`, and
`PageIndexError` for the two `require` and the two `check` failures (all four are `Err` with the Kotlin messages, in Kotlin's
check order). Rust tests are `page_index::<test>`. Em dashes in Kotlin test names are
written as ` - `.

Row rule: a Kotlin test has a row when one of its assertions reads a value `PageIndex.kt` computes: `IndexedPage.url`
(directly, or copied verbatim into a REST, MCP, tree or search payload), `IndexedPage.permalink`, a per-root view method
(`pageUrl`, `assetUrl`, `assetDisplayUrl`, `kindOf`, `caseInsensitiveMatches`, also when it reaches a rendered `href` or
`src` or an asset-upload response), `byUrlPath`, `PageIndex.EMPTY` identity, or a constructor failure. Method, so the
set can be recomputed: every Kotest `test("...")` and JUnit `@Test fun` block under `server/src/test/kotlin` and
`server/src/nativeTest/kotlin` whose body names `.url`, `.permalink`, `.view(`, `byUrlPath`, `PageIndex.EMPTY`,
`.section(`, `PageIndex(`, a call of one of the view methods (not an `override fun`), or a `"url"` or `"permalink"` JSON
key: 126 blocks, each read and classified. The `.url` token matches with any prefix (`?.url`, `!!.url`, `].url`); a
narrower first pass found the same blocks. Added to them: the tests that load a golden carrying a URL. `rg -l url
server/src/test/resources/golden` lists 11 files: the 8 JSON files under `golden/rest` (the page goldens of
`RestGoldenTest`, `ReadGoldenTest`, `SearchGoldenTest` and `WriteGoldenTest`), `golden/tree-shape.txt`
(`TreeBuilderTest`), `golden/canonical-urls.tsv` (`IndexBuilderFixtureTest`, already a block above), and
`golden/link-resolution.tsv` (read over `FixtureIndexStub` by `LinkResolutionGoldenTest`, `ContractSmokeSpikeTest` and
`RenderBridgeTest`, so not `PageIndex` output; those tests are in `model.md`). Also added: the acceptance-suite wrappers
that rerun the golden classes. 46 of the 126 blocks have a row; the other 80 are listed under "Left out" below with the
reason.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/page/PageIndexPerRootIdTest.kt | the SAME id in two DIFFERENT roots constructs, and pageAt returns each root's own page | page_index::the_same_id_in_two_different_roots_constructs_and_page_at_returns_each_roots_own_page | |
| domain/page/PageIndexPerRootIdTest.kt | the SAME id twice in ONE root still throws - the per-root byRootedId uniqueness check | page_index::the_same_id_twice_in_one_root_still_throws_the_per_root_by_rooted_id_uniqueness_check | Kotlin `check` throws IllegalStateException; the Rust returns `Err(PageIndexError::DuplicateRootedId)` with the same message, so the test asserts that `Err` and that its message contains "duplicate (root, page id)", the substring the Kotlin test checks |
| domain/service/IndexBuilderMultiRootTest.kt | per-root URL space: identical slugs in two roots BOTH keep their urlPath and emit DISTINCT root-qualified urls (C3) | `index_multi_root::per_root_url_space_identical_slugs_in_two_roots_both_keep_their_url_path_and_emit_distinct_root_qualified_urls_c3` | Asserts matching non-null relative URL paths, both root-qualified URLs, the within-root loser's null URL path, and exactly one persisted slug collision under docs. |
| domain/service/IndexBuilderMultiRootTest.kt | lowercase rescue is scoped per root: a case-variant in one root never rescues in the other | `index_multi_root::lowercase_rescue_is_scoped_per_root_a_case_variant_in_one_root_never_rescues_in_the_other` | Publishes both roots from disk and probes the same lowercase path in each view. Only docs returns `Docs/Page.md`. |
| domain/service/IndexBuilderRescanTest.kt | slug collision: raw-byte-order winner owns the path; loser is id-only with a persisted issue | `index_rescan::slug_collision_raw_byte_order_winner_owns_the_path_loser_is_id_only_with_a_persisted_issue` | Rebuilds `a b.md` and `a-b.md` on a real tree. Asserts the raw-byte winner's canonical URL, the loser's slug and permalink, both index lookups and the exact persisted `PathSlugCollision`. The narrower PageIndex check is `page_index::a_collision_loser_is_id_only_and_links_to_its_permalink`. |
| domain/service/IndexBuilderRescanTest.kt | a page and a sibling folder sharing a slug both resolve - no collision (ADR-0002) | `index_rescan::a_page_and_a_sibling_folder_sharing_a_slug_both_resolve_no_collision_adr_0002` | Rebuilds the real `docs/setup.md` and `docs/setup/intro.md` tree. Asserts both canonical URLs and the absence of a persisted `PathSlugCollision`. |
| domain/service/IndexBuilderRescanTest.kt | move alias: re-index after a move records old path -> id; a second move collapses the chain | `index_rescan::move_alias_re_index_after_a_move_records_old_path_id_a_second_move_collapses_the_chain` | Checks the canonical URL and complete registry after each move. Both old paths point directly to the same rooted id, including in the SQLite alias repository. |
| domain/service/IndexBuilderRescanTest.kt | a move alias never displaces a new live canonical that claims the vacated path | `index_rescan::a_move_alias_never_displaces_a_new_live_canonical_that_claims_the_vacated_path` | Moves the materialized page and writes a newcomer before the next rebuild. Checks both canonical claims, registry absence and the exact persisted move-alias conflict message. |
| domain/service/IndexBuilderRescanTest.kt | a slug-only change is a move too: editing frontmatter slug records the old canonical path | `index_rescan::a_slug_only_change_is_a_move_too_editing_frontmatter_slug_records_the_old_canonical_path` | Changes only the slug override. Checks the old and new canonical URLs of the same rooted id and the old path's registry alias. |
| domain/service/IndexBuilderRescanTest.kt | live canonical shadows an alias: the alias is dropped and a redirect_conflict issue persisted | `index_rescan::live_canonical_shadows_an_alias_the_alias_is_dropped_and_a_redirect_conflict_issue_persisted` | Publishes a move alias, then reclaims the old path with a fresh page. Checks the new canonical owner, removal from memory and SQLite, and the exact persisted alias-shadow conflict message. |
| domain/service/IndexBuilderCheckpointTest.kt | a MATERIALIZED page moved while the server was down records its alias from the checkpoint; the old URL 301s | `index_builder_runs::a_materialized_page_moved_while_the_server_was_down_records_its_alias_from_the_checkpoint_the_old_url_301s` and `index_builder_checkpoint_wire::rust_only::an_offline_move_answers_the_old_url_301_with_the_exact_location` | The index test checks the persisted checkpoint, canonical URL and alias. The Rust-only wire half serves a fresh builder over the same SQLite state and checks that GET `/docs/docs/start` returns 301 with Location `/docs/archive/start`. |
| domain/service/IndexBuilderCheckpointTest.kt | companion (§5.2 trade-off pinned): an UNMATERIALIZED page moved while down gets a fresh id and no alias | `index_builder_runs::companion_5_2_trade_off_pinned_an_unmaterialized_page_moved_while_down_gets_a_fresh_id_and_no_alias` | Moves the same unmaterialized file while the builder is down, then observes a fresh id at the destination and no persisted alias for the source. |
| domain/service/IndexBuilderCheckpointTest.kt | advisory: a checkpoint deleted before startup degrades to exactly the pre-Phase-2 behavior | `index_builder_runs::advisory_a_checkpoint_deleted_before_startup_degrades_to_exactly_the_pre_phase_2_behavior` | Clears the real checkpoint before restarting over the same app DB. The moved materialized id is indexed at its new URL and the old path has no alias. |
| domain/service/IndexBuilderCheckpointTest.kt | advisory: garbage checkpoint rows load as the empty checkpoint - rebuild succeeds, no alias, no error | `index_builder_runs::advisory_garbage_checkpoint_rows_load_as_the_empty_checkpoint_rebuild_succeeds_no_alias_no_error` | Inserts the same undecodable three-byte id beside the first publish's valid row. The whole load is empty, and the restarted rebuild succeeds at the new URL with no old-path alias. |
| domain/service/IndexBuilderConcurrencyTest.kt | concurrent readers always see a complete old-or-new snapshot across rebuilds | `index_builder_runs::concurrent_readers_always_see_a_complete_old_or_new_snapshot_across_rebuilds` | Four concurrent readers check both allowed page counts, all three map sizes and by-path instance identity through six real rebuilds. |
| domain/service/IndexBuilderFixtureTest.kt | golden URL set: the complete fixture page->url map matches §A4 construction | `index_builder_runs::golden_url_set_the_complete_fixture_page_url_map_matches_a4_construction` | Rebuilds demo-docs and compares all 41 published path-to-URL entries to the Kotlin golden, with separate checks for release notes and the percent-encoded réunion URL. |
| domain/service/IndexBuilderFixtureTest.kt | every page has a stable id, and byRootedId/byPath/byUrlPath agree | `index_builder_runs::every_page_has_a_stable_id_and_by_rooted_id_by_path_by_url_path_agree` | Checks all three lookup-map sizes against the real demo-docs snapshot and compares every path-to-ID binding across two rebuilds over one app DB. |
| domain/service/IndexBuilderFixtureTest.kt | notes/deeply/nested/folder/treasure.md is nested correctly with the full slugified URL | `index_builder_runs::notes_deeply_nested_folder_treasure_md_is_nested_correctly_with_the_full_slugified_url` | Looks up the real fixture page by rooted file path and checks its full URL and the corresponding rooted URL-path lookup. |
| domain/service/IndexBuilderListenerTest.kt | exception policy: a throwing listener is contained - rebuild returns, the snapshot stands, later listeners run | `index_builder_runs::exception_policy_a_throwing_listener_is_contained_rebuild_returns_the_snapshot_stands_later_listeners_run` | One listener panics and another returns `Err`. The rebuild returns the current two-page snapshot and the later listener sees that instance. The `!Arc::ptr_eq(&snapshot, &PageIndex::empty())` assertion checks snapshot identity against the empty singleton. |
| domain/service/IndexPublicationStateTest.kt | should publish updated content without an obsolete plural observation read | `index_assembly::should_publish_updated_content_without_an_obsolete_plural_observation_read` | Checks the initial empty sentinel identity, the distinct published empty snapshot and its empty URL index, and the updated URL. |
| domain/service/IndexPublicationStateTest.kt | should propagate required singular observation failure and recover on retry | `index_assembly::should_propagate_required_singular_observation_failure_and_recover_on_retry` | Checks the same holder survives failure and the retried page has the new URL. |
| domain/service/IndexSnapshotAssemblerTest.kt | should render each root from its URL-complete view and copy the single render result | `index_assembly::should_render_each_root_from_its_url_complete_view_and_copy_the_single_render_result` | Observes both URLs in each root's view, then checks one real render per page, copied output fields, rooted link outcomes, titles, IDs and complete membership. |
| domain/service/IndexSnapshotAssemblerTest.kt | should carry every skipped root page instance while publishing the readable root | `index_assembly::should_carry_every_skipped_root_page_instance_while_publishing_the_readable_root` | Makes the extra root unavailable after a real rebuild. Checks scan and render counts, carried page identity, durable bindings and retirement, limbo, availability and fresh primary publication. Kotlin relied on `pageUrl` throwing for a non-page path. Rust's `page_url` panics there, so the factory asks `kind_of`, which reads the same `by_path` map. |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard buffered issues on a live history failure and record them once on retry | `index_rescan::should_discard_buffered_issues_on_a_live_history_failure_and_record_them_once_on_retry` | Injects a command failure into the three-path history batch. Checks snapshot and listener identity, exact checkpoint maps, the carried page, limbo and zero issue calls or rows. A successful retry publishes the updated bytes and collision URLs and records exactly one issue. |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should record issues from a materialized incomplete scan | `index_rescan::should_record_issues_from_a_materialized_incomplete_scan` | Clears the complete flag on a real scan that supplies all three files. Checks the new snapshot's identity and collision URLs, one issue call and its exact persisted row. |
| domain/service/SearchServiceTest.kt | a hit whose heading left the snapshot degrades to a page-level hit (§B7: stale anchors never emitted) | plainbase-testkit `search_index::a_hit_whose_heading_left_the_snapshot_degrades_to_a_page_level_hit_b7_stale_anchors_never_emitted` | Asserts the degraded hit's `url` equals the real rebuilt page's `IndexedPage::url`; see `ledger/domain/service.md`. Snapshot half: `search_service::tests::a_hit_whose_heading_left_the_snapshot_degrades_to_a_page_level_hit`. |
| domain/service/SearchServiceTest.kt | display fields come from the snapshot: title, url, and the recomputed breadcrumb incl. skipped levels (§B7) | plainbase-testkit `search_index::display_fields_come_from_the_snapshot_title_url_and_the_recomputed_breadcrumb_incl_skipped_levels_b7` | Asserts the hit `url` `/docs/alpha` of the real rebuilt page; see `ledger/domain/service.md`. Snapshot half: `search_service::tests::display_fields_come_from_the_snapshot_and_the_breadcrumb_skips_sibling_levels`. |
| domain/service/TreeBuilderTest.kt | tree shape golden: types, membership, and field values (incl. url) match | `index_assembly::tree_shape_golden_types_membership_and_field_values_incl_url_match` | Rebuilds demo-docs through IndexHarness and compares the normalized shape golden, including URLs and editorial fields. Navigation order and minted IDs are excluded. |
| domain/service/TreeBuilderTest.kt | the deeply nested page sits four folders down with its full url | `index_assembly::the_deeply_nested_page_sits_four_folders_down_with_its_full_url` | Walks the four folders in the rebuilt demo-docs tree and checks both the landing URL and the sole page's full URL. |
| native: domain/service/IndexBuilderNativeTest.kt | rebuild publishes a snapshot with canonical URLs and a rescan after a move records the alias | `index_builder_runs::rebuild_publishes_a_snapshot_with_canonical_urls_and_a_rescan_after_a_move_records_the_alias` | Publishes the one-page snapshot at /docs/docs/start, moves the file, and checks /docs/archive/start and the old path in both the alias registry and the real repository. |
| frameworks/markdown/ProductFixtureRenderTest.kt | should render the rooted asset URL when the product fixture in $source is indexed | `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_scripts_local_product_run_mjs_is_indexed`, `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_src_shell_product_fixture_rs_is_indexed` | Both desktop fixture references resolve through the real index's primary root to `/assets/docs/fixture.svg`. See [the testkit ledger](../testkit/markdown.md). |
| frameworks/discussion/DiscussionWireGoldenTest.kt | page-level list and detail preserve null wire fields and raw Markdown safety | plainbase-testkit `discussion_projection::page_level_list_and_detail_preserve_null_wire_fields_and_raw_markdown_safety` | Compares the whole list JSON and the detail anchor with the Kotlin test's expected values, built from the committed REST discussion goldens with the fixture's ids, page path, starter and clock substituted, and the anchor's content hash filled in. Checks raw Markdown, escaped script markup, the rooted link and successful projection without a registered page store. See [the testkit ledger](../testkit/discussion.md). |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (deploy-guide) | `conformance::rest_golden::get_api_v1_pages_id_matches_the_frozen_golden_deploy_guide` | The 200 response matches `page-deploy-guide.json`, the independently recomputed hash, explicit null fields and the root-qualified citation grammar. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (index.md) | `conformance::rest_golden::get_api_v1_pages_id_matches_the_frozen_golden_index_md` | The 200 response matches `page-index.json`, including the URL and the `docs` segment and independently recomputed hash in the citation URI. |
| frameworks/ktor/RestGoldenTest.kt | an UPPERCASE {id} path parameter resolves to the same page; the response carries lowercase | `conformance::rest_golden::an_uppercase_id_path_parameter_resolves_to_the_same_page_the_response_carries_lowercase` | The uppercase UUID returns 200 with the complete deploy-guide golden and lowercase response ID. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/by-path/{path} returns the IDENTICAL shape and values as by-id | `conformance::rest_golden::get_api_v1_pages_by_path_path_returns_the_identical_shape_and_values_as_by_id` | Both routes return 200. The by-path result equals the by-ID result and the full deploy-guide golden. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id}/html matches the frozen golden (html markup itself is non-frozen) | `conformance::rest_golden::get_api_v1_pages_id_html_matches_the_frozen_golden_html_markup_itself_is_non_frozen` | The 200 response matches the HTML DTO golden after replacing its markup with the placeholder. The original markup supplies the pinned heading IDs, rooted page and asset links, and numeric source markers. |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/tree matches the SHAPE-scoped golden (M4: types, membership, field values incl url) | `conformance::rest_golden::get_api_v1_tree_matches_the_shape_scoped_golden_m4_types_membership_field_values_incl_url` | The composed 200 tree matches `tree.json` after neutral child sorting and masking canonical minted IDs. Seeded IDs, node types, membership, flags and URLs remain part of the comparison. |
| frameworks/ktor/ReadGoldenTest.kt | page-metadata.json - a get_page_metadata projection (id/path/url/content_hash/commit/title/headings) | `conformance::read_golden::page_metadata_json_a_get_page_metadata_projection_id_path_url_content_hash_commit_title_headings` | The 200 metadata response matches the full projection, including the URL, headings and SHA-256 recomputed from `broken.md`. |
| frameworks/ktor/ReadAuthzRouteTest.kt | get_page_metadata happy path: id/path/url/permalink/content_hash/commit/title/headings, headings document order | `read_authz_route::get_page_metadata_happy_path_id_path_url_permalink_content_hash_commit_title_headings_headings_document_order` | The indexed `doc.md` response matches `IndexedPage::url` and `IndexedPage::permalink`, including the literal rooted `/p/docs/{id}` form. |
| frameworks/ktor/RestRoutingTest.kt | by-path resolves canonical AND alias paths; the alias response carries the CURRENT canonical url | `rest_routing::by_path_resolves_canonical_and_alias_paths_the_alias_response_carries_the_current_canonical_url` | Rooted by-path resolves both spellings. The alias carries the seeded ID and the current `/docs/guides/deploy-guide` URL. Rootless and unknown paths get 404. |
| frameworks/ktor/RestRoutingTest.kt | a slug-collision loser keeps url=null yet stays reachable at the bare /p/{id} (serves the shell) | `rest_routing::a_slug_collision_loser_keeps_url_null_yet_stays_reachable_at_the_bare_p_id_serves_the_shell` | The original colliding filenames give the loser an absent snapshot URL and a present JSON null URL. Its bare permalink serves the shell with its no-cache policy, and browsing the file redirects to its rooted permalink. The winner has a snapshot URL. |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok.json - a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | `conformance::write_golden::write_post_ok_json_a_201_create_returns_id_url_content_hash_commit_null_warning_absent` | The composed POST returns 201 with the seeded ID, `/docs/guides/golden-create`, the hash of the exact composed bytes and present-null `commit`. The golden excludes `warning`, and the snapshot supplies the same URL. |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok-unicode.json - a 201 create's url is the slugified urlPath, NOT the raw on-disk path | `conformance::write_golden::write_post_ok_unicode_json_a_201_creates_url_is_the_slugified_url_path_not_the_raw_on_disk_path` | The composed POST returns 201 and matches the golden for `Café Ω`, including the byte-derived hash. The published page and response both carry `/docs/guides/caf%C3%A9-%CF%89`. |
| frameworks/ktor/WriteGoldenTest.kt | the 201 identity falls back to the /p/{root}/{id} permalink for a path-space loser (no fabricated /docs/<raw path>) | `conformance::write_golden::the_201_identity_falls_back_to_the_p_root_id_permalink_for_a_path_space_loser_no_fabricated_docs_raw_path` | In the seeded collision `a-b.md` has a null canonical URL. The create identity resolver returns its exact ID and rooted `/p/docs/{id}` permalink. |
| frameworks/ktor/WriteGoldenTest.kt | the 201 resolves by the WRITTEN LOCATION, so a bare id held by another root can never leak its url | `conformance::write_golden::the_201_resolves_by_the_written_location_so_a_bare_id_held_by_another_root_can_never_leak_its_url` | With the minted ID held in `extra`, the create identity resolver returns the published identity at `docs:guides/ours.md` and `/docs/guides/ours`. |
| frameworks/ktor/WriteRouteCreateTest.kt | a supplied slug drives the filename and the canonical url/slug | `write_route_create::a_supplied_slug_drives_the_filename_and_the_canonical_url_slug` | Creates `guides/short.md`. Reading by the seeded ID returns slug `short` and a canonical URL ending in `short`. |
| frameworks/ktor/AssetUploadRouteTest.kt | an asset upload round-trips and is reachable via /assets after the post-write rebuild | `asset_upload_route::an_asset_upload_round_trips_and_is_reachable_via_assets_after_the_post_write_rebuild` | Upload returns 201 with URL `/assets/docs/guides/diagram.png` and stored path `guides/diagram.png`. The PNG is unchanged on disk and served with status 200 immediately after the rebuild. |
| frameworks/ktor/AssetUploadRouteTest.kt | a + in the filename query becomes a space; an encoded %2B stays a literal + | `asset_upload_route::a_plus_in_the_filename_query_becomes_a_space_an_encoded_2b_stays_a_literal_plus` | Both uploads return 201. `my+file.png` is written as `my file.png` and served verbatim at `/assets/docs/guides/my%20file.png`. `a%2Bb.png` is written as `a+b.png` with the same bytes. |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen sentinel single-hit golden (score-normalized) | `search_golden::get_api_v1_search_matches_the_frozen_sentinel_single_hit_golden_score_normalized` | The frozen search hit carries the exact page URL `/docs/infra/incident-runbook`. |
| frameworks/ktor/SearchGoldenTest.kt | nullable hit fields serialize present-and-NULL on the wire (§A2: url, heading_id, heading_text, commit) | `search_golden::nullable_hit_fields_serialize_present_and_null_on_the_wire_a2_url_heading_id_heading_text_commit` | Searching `quagga` across the same-folder slug collision yields exactly two hits, with `/docs/a/clash` and a present-null URL in either order. |
| frameworks/ktor/SearchInvariantTest.kt | url and title agree with the tree endpoint (§B7: snapshot fields, never engine copies) | `search_invariant::url_and_title_agree_with_the_tree_endpoint_b7_snapshot_fields_never_engine_copies` | The real search and tree routes agree on URL and title for each matching page ID in the same demo-docs index. |
| native: frameworks/ktor/RestApiNativeTest.kt | rest surface serves page json, tree, error envelope, and permalink natively | `conformance::rest_api_native::rest_surface_serves_page_json_tree_error_envelope_and_permalink_natively` | The compiled HTTP module checks the lowercase page ID, rooted URL and citation, the populated guides folder and both date outcomes, the 400 error code, and the redirect before and after a successful rescan. |
| native: frameworks/ktor/SearchRouteNativeTest.kt | search endpoint serves assembled hits and the invalid_query envelope natively | `search_route_native::search_endpoint_serves_assembled_hits_and_the_invalid_query_envelope_natively` | The compiled route emits the indexed page's canonical `/docs/guides/search-smoke` URL and assembles the `usage` heading citation. |
| native: frameworks/ktor/AssetUploadNativeTest.kt | an asset uploads and serves back, natively | `asset_upload_native::an_asset_uploads_and_serves_back_natively` | POST of the original eight bytes returns 201 and a nonempty URL equal to `/assets/docs/guides/n.png`. GET of that URL through the fixture-backed module returns 200 and the same bytes. |
| acceptance/ForeverApiGoldenSuite.kt | PB-REST-1: the REST snapshot corpus (8 frozen-shape tests) | `conformance::forever_api_golden_suite::pb_rest_1_the_rest_snapshot_corpus_8_frozen_shape_tests` | Re-executes the eight standalone REST golden cases and requires eight successful executions. |
| acceptance/ForeverApiGoldenSuite.kt | PB-SEARCH-1: the search snapshot corpus (5 frozen-shape tests, score-normalized) | deferred | `conformance::forever_api_golden_suite::pb_search_1_the_search_snapshot_corpus_5_frozen_shape_tests_score_normalized` selects the five standalone score-normalized search golden cases and requires five successes. The macOS sandbox denied the malformed-percent case's loopback bind. The coordinator owns the unsandboxed execution and closure. |
| acceptance/ForeverApiGoldenSuite.kt | PB-WRITE-1: the write snapshot corpus (13 tests; raw round-trip, 409/422 split, present-null commit, 201 create id+url + url-divergence, unindexed-create url:null, loser permalink fallback, P5 PUT degrade 202 DTO + C1 create degrade 202 DTO) | `conformance::forever_api_golden_suite::pb_write_1_the_write_snapshot_corpus_13_tests_raw_round_trip_409_422_split_present_null_commit_201_create_id_url_url_divergence_unindexed_create_url_null_loser_permalink_fallback_p5_put_degrade_202_dto_c1_create_degrade_202_dto` | Re-executes ten standalone wire cases and four protocol cases, including the reason vocabulary, and requires at least thirteen successful executions. |
| acceptance/ForeverApiGoldenSuite.kt | PB-READ-2: validate_links (broken + clean) + get_page_metadata wire shapes are frozen (3 cases) | `conformance::forever_api_golden_suite::pb_read_2_validate_links_broken_clean_get_page_metadata_wire_shapes_are_frozen_3_cases` | Re-executes the two standalone link-validation goldens and the page-metadata golden and requires three successful executions. |

Left out (the other 80 of the 126 blocks):
- `PageIndex` built or returned only as a fixture for another subject (34): `domain/service/DiscussionPageResolverTest.kt`
  (6), `domain/service/DiscussionUnsyncedTest.kt` (7), `domain/service/LinkCheckerRootedAnchorTest.kt` (2, the link
  checker's broken-anchor report), `frameworks/sqldelight/SqlDelightPageCheckpointRepositoryTest.kt` (1),
  `frameworks/ktor/GuardedDiscussionFacadeTest.kt` (4), `frameworks/discussion/DiscussionCancellationTest.kt` (2),
  `DiscussionDbTest.kt` (2), `DiscussionHeapProbeTest.kt` (1), `DiscussionPageSupplierCacheTest.kt` (1),
  `DiscussionWatchFreshnessTest.kt` (1), and the other 7 tests of `DiscussionWireGoldenTest.kt`.
  `domain/service/SearchIndexerTest.kt` builds its snapshot in a helper outside any test block, also as a fixture.
- Which pages a rebuild published, read through `section(root).pages`, `.folders` or `.assets` (21): the subject is the
  builder's carry, absence and scan policy, not the lookup. `AbsenceAuthorityTest.kt` (3),
  `AbsenceInterleavingHarnessTest.kt` (2), `ObservationEpochConvergenceTest.kt` (1), `RootDeleteAuthorityTest.kt` (6),
  `SearchRetirementRecoveryTest.kt` (3), `IndexBuilderMultiRootTest.kt` "R17: a carried down-root page whose bare id a
  scanned root now holds SURVIVES the snapshot (nothing filters a carry)", `IndexSnapshotAssemblerTest.kt` "should
  preserve an unread incumbent and publish a fresh peer on a complete walk" and "should publish fresh peer content while
  omitting an incumbent from an incomplete walk", `frameworks/objectstore/ObjectListReadCompletenessTest.kt` (2),
  `frameworks/ktor/AssetUploadRouteTest.kt` "a retry after a written-but-unindexed upload self-heals: the Exists branch
  rebuilds, then 409, and the asset is now served" (ported in [the HTTP ledger](../http/ktor-routes.md)).
- A root view handed to a renderer, asserting render cost or determinism (3): `frameworks/markdown/RenderCorpusPerfTest.kt`,
  `domain/service/MultiRootCorpusPerfTest.kt`, `native: acceptance/Phase1AcceptanceNativeTest.kt`.
- A `url` or `permalink` of another type (22): `LinkOutcome.url` over `FixtureIndexStub`
  (`frameworks/spike/ContractSmokeSpikeTest.kt`, `domain/service/LinkResolutionGoldenTest.kt` "ordinary mmd links
  browse while image mmd links fetch guarded source bytes"); object-store URLs (`frameworks/git/Stage0cW3DrShutdownTest.kt`,
  2); `RootedPageId.permalink` (`domain/root/RootedPageIdTest.kt`, 2, and `native: frameworks/ktor/ReadDtoNativeTest.kt`,
  both in the root ledger); the permalink route's responses to stubbed read-facade outcomes (`frameworks/ktor/MarkdownRouteTest.kt`, 2,
  `ProposalContentPolicyTest.kt`, 2); ambiguous-id candidate URLs (`AmbiguousPageIdWireTest.kt`, 3,
  `BareArmFailClosedTest.kt`, 1); `TreeBuilder`'s own folder and diagram URLs (`TreeBuilderTest.kt` "configured folder
  labels override sidecar titles without changing canonical urls", "folder url is percent-encoded on emit; a
  collision-loser folder (and its subtree) carries null", "lowercase mmd files are typed leaves, retain exact source
  paths, and do not affect pageCount", and `MultiRootRuntimeTest.kt` "tree display names are optional labels and never
  replace root url segments"); the create route's literal null (`WriteGoldenTest.kt` "a created-but-unindexed 201
  carries url:null (no fabricated /docs/... from the raw path)", `PageCreateRoutes.kt:312`); wire types only
  (`SearchRouteShapeContract.kt`, 2).
- Tests that run `PageIndex` only through the real index builder, with no assertion naming a value in the row rule:
  the files that use a harness or `builder.rebuild()` (`rg -l 'IndexHarness|harness\.builder|builder\.rebuild\(\)'
  server/src/test/kotlin server/src/nativeTest/kotlin`, 115 files) minus the files above. Their subject is the builder,
  write pipeline, search, discussions or routes.

Rust tests with no Kotlin counterpart, pinning behavior read from `PageIndex.kt`. Their expected values are the compiled
Kotlin `PageIndex` run on the same inputs (a JVM oracle over `server/build/classes`):
`page_index::the_rescue_folds_with_the_jdk_mapping_and_lists_pages_then_assets_then_directories` (JDK case mapping,
order, self excluded), `page_index::kind_of_prefers_page_then_asset_then_directory_and_the_rescue_keeps_each_entry`,
`page_index::urls_percent_encode_the_url_path_under_the_root`, `page_index::by_url_path_skips_losers_and_keeps_page_order`,
`page_index::an_unknown_root_gets_an_empty_section_under_its_name_and_the_primary_rooted_empty_view`,
`page_index::construction_refusals_keep_the_kotlin_order_and_messages`,
`page_index::a_duplicate_url_path_is_refused_before_a_duplicate_id`. Pinning the shared-instance rule read from the source
(`IndexBuilder.kt:168` compares with `===`): `page_index::empty_is_one_shared_snapshot_and_a_new_empty_index_is_another`.
The `PageIndex` halves of builder tests, with those tests' inputs, are named in the table:
`page_index::identical_url_paths_in_two_roots_emit_distinct_root_qualified_urls`,
`page_index::the_lowercase_rescue_is_scoped_per_root`, `page_index::a_collision_loser_is_id_only_and_links_to_its_permalink`.

## Optional page URL lookup

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| none (Rust-only) | | `page_index::tests::non_page_path_page_url_returns_none` | A path registered only as an asset has no page URL. |
| none (Rust-only) | | `page_index::tests::empty_view_page_url_returns_none` | An empty view for an unknown root has no page URL. |

## Asset writes at the store

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/AssetUploadRouteTest.kt | writeAssetExclusive rejects a scan-skipped/excluded leaf and allows a normal asset (unit level) | plainbase-testkit `index_write_db::write_asset_exclusive_rejects_a_scan_skipped_excluded_leaf_and_allows_a_normal_asset_unit_level` | Calls `LocalContentStore::write_asset_exclusive` directly, as Kotlin does, with the same PNG bytes, the production content hash and a scanned temporary root. `guides/_folder.yaml` and `guides/.secret.png` are Rejected and leave `guides/` empty; `guides/ok.png` is Created with the bytes' hash and written verbatim; a DATA_DIR that strictly contains the content root lets `guides/fine.png` be Created. Seen red with the asset branch's rejection gate removed (the folder file was Created), under which plainbase-fs `local_content_store::write::tests::create_exclusive_rejects_exactly_the_segment_names_scan_skips_folder_yaml_dotfile_ignore_glob` stayed green, so the asset branch is pinned on its own. |

## Request-time citation reads

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/HistoryCitationTest.kt | the read path makes no git call (a spy provider records zero log/diff/lastCommits during GET/search) | plainbase-testkit `history_routes::the_read_path_makes_no_git_call_a_spy_provider_records_zero_log_diff_last_commits_during_get_search` | A spy wrapping the real Git provider resets after the initial rebuild. Three requests each for page JSON, page HTML and `q=quagga` return 200 with zero `log`, `diff` or `last_commits` calls. |
