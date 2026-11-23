# Ledger: plainbase-domain, package `page`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/page/<file>.rs`, written as `<file>::<test>`.

Ported in this unit: `Frontmatter`, `FrontmatterValue` (with `Scalar` and `StringList`), `FrontmatterBlock` (with
`Detection`, `Present` and `Absent`), `FrontmatterParser`, `Heading`, `PageId`, `ProposalId`, `Citation`. `PageIndexView` is
ported by the model-page unit and `PageIndex` by the page-index unit (sections below). The Kotlin stdlib behaviors `Uuid.parseOrNull` and
`Uuid.fromByteArray` live in `kt` (`kt::uuid_parse_or_null`, `kt::uuid_from_byte_array`) and are tested there.

A Rust identifier cannot start with a digit, so a Kotlin name starting with "16" gets a leading underscore.

## Citation

No Kotlin test constructs `Citation` directly or checks `Citation.uri` alone, so no Kotlin test is ported here. The Rust
`uri()` is a method derived from the fields, and the three Rust tests below pin its text against the Kotlin format string
`plainbase://{root}/{page_id}["#"heading_id]"@"ref`. Their two expected URIs are also what the compiled Kotlin `Citation`
returns on the same inputs.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (deploy-guide) | deferred | Needs the REST page route and its payload, not ported. Asserts the whole payload against `page-deploy-guide.json`, whose citation `uri` is `plainbase://docs/<id>@{{content_hash}}`, then that the `uri` matches the citation grammar and that `commit` is present and null |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (index.md) | deferred | Needs the REST page route, not ported. Asserts the whole payload, citation `uri` included, against `page-index.json` |
| frameworks/ktor/RestGoldenTest.kt | an UPPERCASE {id} path parameter resolves to the same page; the response carries lowercase | deferred | Needs the REST page route, not ported. Asserts the payload against `page-deploy-guide.json`, so the citation `uri` carries the lowercase id |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/by-path/{path} returns the IDENTICAL shape and values as by-id | deferred | Needs the REST page routes, not ported. Asserts the payload, citation `uri` included, against `page-deploy-guide.json` |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id}/html matches the frozen golden (html markup itself is non-frozen) | deferred | Needs the REST html route, not ported. Asserts the payload, citation `uri` included, against `page-html-deploy-guide.json` |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen sentinel single-hit golden (score-normalized) | deferred | Needs the search route, not ported. Asserts the hit against `search-sentinel-hit.json`, whose citation `uri` has the `#postmortems` heading fragment |
| acceptance/ForeverApiGoldenSuite.kt | PB-REST-1: the REST snapshot corpus (8 frozen-shape tests) | deferred | Runs the `RestGoldenTest` class through `SelectedSuite`; its citation rows are above. The suite wrapper belongs to the acceptance harness |
| acceptance/ForeverApiGoldenSuite.kt | PB-SEARCH-1: the search snapshot corpus (5 frozen-shape tests, score-normalized) | deferred | Runs the `SearchGoldenTest` class through `SelectedSuite`; its citation row is above. The suite wrapper belongs to the acceptance harness |
| frameworks/ktor/HistoryCitationTest.kt | GET /pages/{id} carries a normalized non-null commit in Git mode | deferred | Needs the REST page route and the Git history provider, not ported. Asserts the citation `commit` |
| frameworks/ktor/HistoryCitationTest.kt | a search hit carries a normalized non-null commit in Git mode | deferred | Needs the search route and the Git history provider, not ported. Asserts the search hit's citation `commit` |
| domain/service/SearchServiceTest.kt | display fields come from the snapshot: title, url, and the recomputed breadcrumb incl. skipped levels (§B7) | deferred | `IndexHarness` and its real renderer, `PulldownRenderer`, are ported. The test is assigned to `tests-index-write-search-db` and awaits porting. Snapshot half: `search_service::tests::display_fields_come_from_the_snapshot_and_the_breadcrumb_skips_sibling_levels`. Asserts the citation `uri`. |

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
- Tests that run `FrontmatterBlock.detect` as an oracle on another component's bytes: `domain/service/FrontmatterPatcherOracleTest.kt:84`
  and `frameworks/ktor/OkfDocumentInteropTest.kt:102` (both assert `detect(...) is Present` on output another
  component wrote), and `ReanchorGoldenTest.kt:47`, `SelectionResolverTest.kt:187-250`,
  `DiscussionCodecOracleTest.kt:87-187`, `SelectionResolverRenderedTest.kt:37` and `AdoptionPassTest.kt:855` (which
  take `bodyStart` or the block offsets as a reference value).
- `frameworks/markdown/FrontmatterExtractionTest.kt`: its assertions are the reader's value parsing (subset
  enforcement, quotes, list shapes, duplicate keys). Its "inner `--- x` line" test documents a reader degradation,
  not a detector result.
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
| domain/service/IndexBuilderMultiRootTest.kt | per-root URL space: identical slugs in two roots BOTH keep their urlPath and emit DISTINCT root-qualified urls (C3) | deferred | Asserts `url` is `/docs/guides/setup` and `/extra/guides/setup` and the within-root loser's null `urlPath`. The `PageIndex` half, on the snapshot that tree publishes, is page_index::identical_url_paths_in_two_roots_emit_distinct_root_qualified_urls. The `PathSlugCollision` assertion is in `model.md`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderMultiRootTest.kt | lowercase rescue is scoped per root: a case-variant in one root never rescues in the other | deferred | Asserts `caseInsensitiveMatches` on each root's view. The `PageIndex` half, with the test's paths and probe, is page_index::the_lowercase_rescue_is_scoped_per_root. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own `World` over real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderRescanTest.kt | slug collision: raw-byte-order winner owns the path; loser is id-only with a persisted issue | deferred | Asserts the winner's `url` `/docs/a-b`, the loser's null `url`, `pageAt(loser.rooted)`, `byUrlPath[a-b]`, and the loser's `pageUrl` `/p/docs/{id}`. The `PageIndex` half is page_index::a_collision_loser_is_id_only_and_links_to_its_permalink. The issue assertion is in `model.md`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderRescanTest.kt | a page and a sibling folder sharing a slug both resolve - no collision (ADR-0002) | deferred | Asserts `url` `/docs/docs/setup` and `/docs/docs/setup/intro`; the `url` half is in page_index::a_collision_loser_is_id_only_and_links_to_its_permalink. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderRescanTest.kt | move alias: re-index after a move records old path -> id; a second move collapses the chain | deferred | Asserts `url` after each move. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderRescanTest.kt | a move alias never displaces a new live canonical that claims the vacated path | deferred | Asserts `url` and a `byUrlPath` lookup. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderRescanTest.kt | a slug-only change is a move too: editing frontmatter slug records the old canonical path | deferred | Asserts `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderRescanTest.kt | live canonical shadows an alias: the alias is dropped and a redirect_conflict issue persisted | deferred | Reads the newcomer through `byUrlPath`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderCheckpointTest.kt | a MATERIALIZED page moved while the server was down records its alias from the checkpoint; the old URL 301s | deferred | Asserts `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1), and a Ktor test application (T3). |
| domain/service/IndexBuilderCheckpointTest.kt | companion (§5.2 trade-off pinned): an UNMATERIALIZED page moved while down gets a fresh id and no alias | deferred | Reads ids through `byUrlPath`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderCheckpointTest.kt | advisory: a checkpoint deleted before startup degrades to exactly the pre-Phase-2 behavior | deferred | Asserts `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderCheckpointTest.kt | advisory: garbage checkpoint rows load as the empty checkpoint - rebuild succeeds, no alias, no error | deferred | Asserts `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexBuilderConcurrencyTest.kt | concurrent readers always see a complete old-or-new snapshot across rebuilds | deferred | Checks `byUrlPath.size == pages.size` on every snapshot a reader sees. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | golden URL set: the complete fixture page->url map matches §A4 construction | deferred | Asserts every page's `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | every page has a stable id, and byRootedId/byPath/byUrlPath agree | deferred | Asserts the three maps agree and `byUrlPath.size == pages.size`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderFixtureTest.kt | notes/deeply/nested/folder/treasure.md is nested correctly with the full slugified URL | deferred | Asserts `url` and a `byUrlPath` lookup. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexBuilderListenerTest.kt | exception policy: a throwing listener is contained - rebuild returns, the snapshot stands, later listeners run | deferred | Asserts the published snapshot is not `PageIndex.EMPTY` by identity (`PageIndex::empty()` with `Arc::ptr_eq`). Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on IndexHarness (T1). |
| domain/service/IndexPublicationStateTest.kt | should publish updated content without an obsolete plural observation read | deferred | Asserts `PageIndex.EMPTY` identity before and after an empty rebuild, `byUrlPath.size`, and `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexPublicationStateTest.kt | should propagate required singular observation failure and recover on retry | deferred | Asserts `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| domain/service/IndexSnapshotAssemblerTest.kt | should render each root from its URL-complete view and copy the single render result | deferred | `IndexSnapshotAssembler` (U3), `IndexBuilder` (U8), and `IndexHarness` (T1) are ported. The harness provides `LocalContentStore` and `PulldownRenderer`, the Rust counterpart to `FlexmarkRenderer`. The test is assigned to `tests-index-build` and awaits porting. Asserts `pageUrl` through each root's view (also a row in `model.md`). |
| domain/service/IndexSnapshotAssemblerTest.kt | should carry every skipped root page instance while publishing the readable root | deferred | `IndexSnapshotAssembler` (U3), `IndexBuilder` (U8), and `IndexHarness` (T1) are ported. The harness provides `LocalContentStore` and `PulldownRenderer`, the Rust counterpart to `FlexmarkRenderer`. The test is assigned to `tests-index-build` and awaits porting. Its renderer factory tells roots apart with `runCatching { view.pageUrl(...) }.isSuccess`, which depends on `pageUrl` throwing for a non-page path. Rust's `page_url` panics there, so the port needs `catch_unwind` or a `kind_of` probe. `model.md` lists this test under "Left out" because its assertions are about publication. This row tracks only the dependence on `pageUrl` throwing. |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard buffered issues on a live history failure and record them once on retry | deferred | `IndexSourceReader` (U3) and `IndexBuilder` (U8) are ported. This test wires its own buffering graph. The Rust testkit provides the real adapters: `LocalContentStore`, `PulldownRenderer`, `FrontmatterReader`, and the app DB repositories. The test is assigned to `tests-index-build` and awaits porting. Asserts the winner's `url` and the loser's null `url`. |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should record issues from a materialized incomplete scan | deferred | `IndexSourceReader` (U3) and `IndexBuilder` (U8) are ported. This test wires its own buffering graph. The Rust testkit provides the real adapters: `LocalContentStore`, `PulldownRenderer`, `FrontmatterReader`, and the app DB repositories. The test is assigned to `tests-index-build` and awaits porting. Asserts `url` and a null `url`. |
| domain/service/SearchServiceTest.kt | a hit whose heading left the snapshot degrades to a page-level hit (§B7: stale anchors never emitted) | deferred | `IndexHarness` and its real renderer, `PulldownRenderer`, are ported. The test is assigned to `tests-index-write-search-db` and awaits porting. Snapshot half: `search_service::tests::a_hit_whose_heading_left_the_snapshot_degrades_to_a_page_level_hit`. Asserts the hit `url`, which `SearchService.kt:130` copies from `IndexedPage.url`. |
| domain/service/SearchServiceTest.kt | display fields come from the snapshot: title, url, and the recomputed breadcrumb incl. skipped levels (§B7) | deferred | `IndexHarness` and its real renderer, `PulldownRenderer`, are ported. The test is assigned to `tests-index-write-search-db` and awaits porting. Snapshot half: `search_service::tests::display_fields_come_from_the_snapshot_and_the_breadcrumb_skips_sibling_levels`. Asserts the hit `url` `/docs/alpha`. |
| domain/service/TreeBuilderTest.kt | tree shape golden: types, membership, and field values (incl. url) match | deferred | `IndexHarness` is ported. The test is assigned to `tests-index-build` and awaits porting. The builder half, `tree_builder::tests::the_demo_docs_tree_matches_the_tree_shape_golden`, uses a scan that omits frontmatter keys (see TreeBuilder in `service.md`). `golden/tree-shape.txt` carries each page node's `url`, which `TreeBuilder.kt:133` copies from `IndexedPage.url`. |
| domain/service/TreeBuilderTest.kt | the deeply nested page sits four folders down with its full url | deferred | `IndexHarness` is ported. The test is assigned to `tests-index-build` and awaits porting. Builder half: `tree_builder::tests::the_treasure_page_sits_four_folders_down_with_its_full_url`. Asserts the page node `url` (the folder `url` beside it is `TreeBuilder`'s own). |
| native: domain/service/IndexBuilderNativeTest.kt | rebuild publishes a snapshot with canonical URLs and a rescan after a move records the alias | deferred | Asserts `url`. Round 6 U8 has since ported `IndexBuilder`, so it no longer blocks this row; the test runs on its own graph of real adapters (`LocalContentStore`, `FlexmarkRenderer`, the SQLDelight repositories), which the testkit provides (T1). |
| frameworks/markdown/ProductFixtureRenderTest.kt | should render the rooted asset URL when the product fixture in $source is indexed | `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_scripts_local_product_run_mjs_is_indexed`, `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_src_shell_product_fixture_rs_is_indexed` | Both desktop fixture references resolve through the real index's primary root to `/assets/docs/fixture.svg`. See [the testkit ledger](../testkit/markdown.md). |
| frameworks/discussion/DiscussionWireGoldenTest.kt | page-level list and detail preserve null wire fields and raw Markdown safety | plainbase-testkit `discussion_projection::page_level_list_and_detail_preserve_null_wire_fields_and_raw_markdown_safety` | Compares the whole list JSON and the detail anchor with the Kotlin test's expected values, built from the committed REST discussion goldens with the fixture's ids, page path, starter and clock substituted, and the anchor's content hash filled in. Checks raw Markdown, escaped script markup, the rooted link and successful projection without a registered page store. See [the testkit ledger](../testkit/discussion.md). |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (deploy-guide) | deferred | Needs the REST page route, not ported. `page-deploy-guide.json` carries the page `url` |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id} matches the frozen golden (index.md) | deferred | Needs the REST page route, not ported. `page-index.json` carries the page `url` |
| frameworks/ktor/RestGoldenTest.kt | an UPPERCASE {id} path parameter resolves to the same page; the response carries lowercase | deferred | Needs the REST page route, not ported. Compares against `page-deploy-guide.json`, `url` included |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/by-path/{path} returns the IDENTICAL shape and values as by-id | deferred | Needs the REST page routes and `byUrlPath`, not ported. Compares against `page-deploy-guide.json` |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/pages/{id}/html matches the frozen golden (html markup itself is non-frozen) | deferred | Needs the REST html route, not ported. `page-html-deploy-guide.json` carries `url`; the test also asserts the html holds `href="/docs/infra/kubernetes"` and `src="/assets/docs/infra/assets/diagram.svg"`, the root view's page and asset URLs |
| frameworks/ktor/RestGoldenTest.kt | GET /api/v1/tree matches the SHAPE-scoped golden (M4: types, membership, field values incl url) | deferred | Needs the tree route, not ported. `tree.json` carries page node `url`s copied from `IndexedPage.url` |
| frameworks/ktor/ReadGoldenTest.kt | page-metadata.json - a get_page_metadata projection (id/path/url/content_hash/commit/title/headings) | deferred | Needs the metadata route, not ported. `page-metadata.json` carries the page `url` |
| frameworks/ktor/ReadAuthzRouteTest.kt | get_page_metadata happy path: id/path/url/permalink/content_hash/commit/title/headings, headings document order | deferred | Needs the metadata route, not ported. Asserts the wire `url` and `permalink` equal `IndexedPage.url` and `.permalink` |
| frameworks/ktor/RestRoutingTest.kt | by-path resolves canonical AND alias paths; the alias response carries the CURRENT canonical url | deferred | Needs the REST by-path route and the alias registry, not ported. Asserts `url` `/docs/guides/deploy-guide` |
| frameworks/ktor/RestRoutingTest.kt | a slug-collision loser keeps url=null yet stays reachable at the bare /p/{id} (serves the shell) | deferred | Needs the REST routes, not ported. Asserts the loser's null `url` on the snapshot and the wire |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok.json - a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | deferred | Needs the create route, not ported. `write-post-ok.json` carries the created page's `url` |
| frameworks/ktor/WriteGoldenTest.kt | write-post-ok-unicode.json - a 201 create's url is the slugified urlPath, NOT the raw on-disk path | deferred | Needs the create route, not ported. `write-post-ok-unicode.json` carries the percent-encoded `url` |
| frameworks/ktor/WriteGoldenTest.kt | the 201 identity falls back to the /p/{root}/{id} permalink for a path-space loser (no fabricated /docs/<raw path>) | deferred | Needs the create route, not ported. The fallback is taken because the loser's `IndexedPage.url` is null (`PageCreateRoutes.kt:388`) |
| frameworks/ktor/WriteGoldenTest.kt | the 201 resolves by the WRITTEN LOCATION, so a bare id held by another root can never leak its url | deferred | Needs the create route, not ported. Asserts the `url` of the page at the written location |
| frameworks/ktor/WriteRouteCreateTest.kt | a supplied slug drives the filename and the canonical url/slug | deferred | Needs the create route, not ported. Asserts the created `url` ends with the slug |
| frameworks/ktor/AssetUploadRouteTest.kt | an asset upload round-trips and is reachable via /assets after the post-write rebuild | deferred | Needs the asset upload route, not ported. Asserts `url` `/assets/docs/guides/diagram.png`, from the root view's `assetUrl` (`GuardedMutatingFacade.kt:581`) |
| frameworks/ktor/AssetUploadRouteTest.kt | a + in the filename query becomes a space; an encoded %2B stays a literal + | deferred | Needs the asset upload route, not ported. Asserts `url` `/assets/docs/guides/my%20file.png` from `assetUrl` |
| frameworks/ktor/SearchGoldenTest.kt | GET /api/v1/search matches the frozen sentinel single-hit golden (score-normalized) | deferred | Needs the search route, not ported. `search-sentinel-hit.json` carries the hit `url` |
| frameworks/ktor/SearchGoldenTest.kt | nullable hit fields serialize present-and-NULL on the wire (§A2: url, heading_id, heading_text, commit) | deferred | Needs the search route, not ported. Asserts hit urls `/docs/a/clash` and null (a collision loser) |
| frameworks/ktor/SearchInvariantTest.kt | url and title agree with the tree endpoint (§B7: snapshot fields, never engine copies) | deferred | Needs the search and tree routes, not ported. Asserts each hit `url` equals the tree node `url`, both copied from `IndexedPage.url` |
| native: frameworks/ktor/RestApiNativeTest.kt | rest surface serves page json, tree, error envelope, and permalink natively | deferred | Needs the REST routes in the native image, not ported. Asserts the page `url` `/docs/guides/native` |
| native: frameworks/ktor/SearchRouteNativeTest.kt | search endpoint serves assembled hits and the invalid_query envelope natively | deferred | Needs the search route in the native image, not ported. Asserts the hit `url` |
| native: frameworks/ktor/AssetUploadNativeTest.kt | an asset uploads and serves back, natively | deferred | Needs the asset upload route in the native image, not ported. Asserts `url` `/assets/docs/guides/n.png` |
| acceptance/ForeverApiGoldenSuite.kt | PB-REST-1: the REST snapshot corpus (8 frozen-shape tests) | deferred | Reruns `RestGoldenTest` through `SelectedSuite`; its rows are above |
| acceptance/ForeverApiGoldenSuite.kt | PB-SEARCH-1: the search snapshot corpus (5 frozen-shape tests, score-normalized) | deferred | Reruns `SearchGoldenTest`; its rows are above |
| acceptance/ForeverApiGoldenSuite.kt | PB-WRITE-1: the write snapshot corpus (13 tests; raw round-trip, 409/422 split, present-null commit, 201 create id+url + url-divergence, unindexed-create url:null, loser permalink fallback, P5 PUT degrade 202 DTO + C1 create degrade 202 DTO) | deferred | Reruns `WriteGoldenTest`; its rows are above |
| acceptance/ForeverApiGoldenSuite.kt | PB-READ-2: validate_links (broken + clean) + get_page_metadata wire shapes are frozen (3 cases) | deferred | Reruns `ReadGoldenTest`; its row is above |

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
  rebuilds, then 409, and the asset is now served".
- A root view handed to a renderer, asserting render cost or determinism (3): `frameworks/markdown/RenderCorpusPerfTest.kt`,
  `domain/service/MultiRootCorpusPerfTest.kt`, `native: acceptance/Phase1AcceptanceNativeTest.kt`.
- A `url` or `permalink` of another type (22): `LinkOutcome.url` over `FixtureIndexStub`
  (`frameworks/spike/ContractSmokeSpikeTest.kt`, `domain/service/LinkResolutionGoldenTest.kt` "ordinary mmd links
  browse while image mmd links fetch guarded source bytes"); object-store URLs (`frameworks/git/Stage0cW3DrShutdownTest.kt`,
  2); `RootedPageId.permalink` (`domain/root/RootedPageIdTest.kt`, 2, and `native: frameworks/ktor/ReadDtoNativeTest.kt`,
  both in the root ledger); the read facade's `permalink` method (`frameworks/ktor/MarkdownRouteTest.kt`, 2,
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
`page_index::page_url_on_a_non_page_path_panics_with_the_kotlin_message`,
`page_index::the_empty_view_page_url_panics_with_the_kotlin_message`,
`page_index::construction_refusals_keep_the_kotlin_order_and_messages`,
`page_index::a_duplicate_url_path_is_refused_before_a_duplicate_id`. Pinning the shared-instance rule read from the source
(`IndexBuilder.kt:168` compares with `===`): `page_index::empty_is_one_shared_snapshot_and_a_new_empty_index_is_another`.
The `PageIndex` halves of builder tests, with those tests' inputs, are named in the table:
`page_index::identical_url_paths_in_two_roots_emit_distinct_root_qualified_urls`,
`page_index::the_lowercase_rescue_is_scoped_per_root`, `page_index::a_collision_loser_is_id_only_and_links_to_its_permalink`.
