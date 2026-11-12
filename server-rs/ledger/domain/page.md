# Ledger: plainbase-domain, package `page`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/page/<file>.rs`, written as `<file>::<test>`.

Ported in this unit: `Frontmatter`, `FrontmatterValue` (with `Scalar` and `StringList`), `FrontmatterBlock` (with
`Detection`, `Present` and `Absent`), `FrontmatterParser`, `Heading`, `PageId`, `ProposalId`, `Citation`. Not yet ported
(later rounds): `PageIndex`. `PageIndexView` is ported by the model-page unit (see below). The Kotlin stdlib behaviors `Uuid.parseOrNull` and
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
| domain/service/SearchServiceTest.kt | display fields come from the snapshot: title, url, and the recomputed breadcrumb incl. skipped levels (§B7) | deferred | Needs `SearchService` and the search provider, not ported. Asserts the citation `uri` |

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
| domain/page/PageIndexPerRootIdTest.kt | the SAME id in two DIFFERENT roots constructs, and pageAt returns each root's own page | deferred | Exercises `PageIndex`, a later round |
| domain/page/PageIndexPerRootIdTest.kt | the SAME id twice in ONE root still throws - the per-root byRootedId uniqueness check | deferred | Exercises `PageIndex`, a later round |
| domain/root/RootNameIdOverlapTest.kt | the deterministic 32-hex overlap witness is rejected | deferred | Needs `RootName` (unit `domain/root`, not merged here). The `PageId` half, that `"a" * 32` is a page id, is page_id::the_32_hex_overlap_witness_is_a_page_id |
| domain/root/RootNameIdOverlapTest.kt | every generated 32-hex page-id shape is rejected as a root name | deferred | Needs `RootName`. The `PageId` half, with the Kotlin generator `[0-9a-f]{32}`, is page_id::every_generated_32_hex_string_is_a_page_id |
| domain/root/RootNameIdOverlapTest.kt | every accepted root name is rejected by the page-id parser | deferred | Needs `RootName` to filter the generated strings |
| domain/root/RootNameTest.kt | of never accepts a string the slug rule rejects (property) | deferred | Needs `RootName`; `PageId.of` is one term of its expected value |
| domain/root/RootNameTest.kt | of accepts every in-rule string (property over the slug alphabet) | deferred | Needs `RootName`; `PageId.of` decides which generated strings are checked |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | a known UUID encodes to exactly its msb\|\|lsb big-endian 16 bytes | deferred | Needs `PageIdColumnAdapter` (crate `plainbase-store`). The `PageId` half, with the Kotlin input, is page_id::a_known_uuid_is_exactly_its_msb_lsb_big_endian_16_bytes |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | encode equals msb\|\|lsb for arbitrary UUIDs and decode(encode) is the identity | deferred | Needs `PageIdColumnAdapter`. The `PageId` half, with the Kotlin generators (two arbitrary longs), is page_id::bytes_equal_msb_lsb_for_arbitrary_uuids_and_decode_is_the_inverse |
| domain/service/SectionSplitterPropertyTest.kt | §C2 scalar-or-list collapse: a scalar tags/aliases value reads as a one-item list | deferred | Needs `SectionSplitter` and `IndexedPage`. The `Frontmatter.strings` half, with the Kotlin inputs, is frontmatter::a_scalar_tags_aliases_value_reads_as_a_one_item_list |
| frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter - the head is body content, no values parsed | deferred | Pins the detector's opener rule through `FrontmatterReader` and `FlexmarkRenderer` (crate `plainbase-markdown`). The detector half, with the Kotlin input, is frontmatter_block::the_bridge_inputs_split_where_the_reader_and_renderer_expect |
| frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | deferred | Same blocker. Detector half: frontmatter_block::the_bridge_inputs_split_where_the_reader_and_renderer_expect |
| frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | deferred | Same blocker. Detector half: frontmatter_block::the_bridge_inputs_split_where_the_reader_and_renderer_expect |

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
with no Kotlin counterpart. Tests that assert the output of a `PageIndexView` implementation are in the table below;
the model ledger (`ledger/domain/model.md`) holds the rows whose subject is `WriteOutcome`, `LinkOutcome` or `PageLink`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/IndexBuilderMultiRootTest.kt | lowercase rescue is scoped per root: a case-variant in one root never rescues in the other | deferred | Needs the `PageIndex` snapshot and its per-root views (`domain/page/PageIndex.kt`, not ported). Asserts `caseInsensitiveMatches` output on each root's view |
| domain/service/IndexBuilderRescanTest.kt | slug collision: raw-byte-order winner owns the path; loser is id-only with a persisted issue | deferred | Needs `PageIndex` and the index builder, not ported. Asserts the loser's `pageUrl` is `/p/docs/{id}` |

Left out: `domain/service/FixtureIndexStub.kt` is a helper that implements `PageIndexView` over a fixture path set. It is
not a test.

The Kotlin `PageIndexView` KDoc gives the contract for the Rust port: the default `caseInsensitiveMatches` is empty and
silently downgrades every rescue scan. The Kotlin KDoc says the rescue match is ASCII-only, while the Kotlin `PageIndex`
lowercases with the full Unicode mapping (`PageIndex.kt`, not ported). That disagreement is not resolved by this unit.
