# Ledger: plainbase-domain, package `render`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/` (JVM). Paths marked `native:` are under
`server/src/nativeTest/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/render/<file>.rs`, written as `<file>::<test>`.

## Unit: MarkdownRenderer

Ported in this unit: `MarkdownRenderer` (the render port), `RenderedPage`, `SourceBlockKind`, `SourceBlock`,
`RenderedSection`. `HeadingSlugger` and `HeadingIdAllocator` belong to another unit and are recorded under that unit's
heading.

No Kotlin test exercises these files alone, so no Kotlin test is ported here. Two Rust tests have no Kotlin counterpart:
`markdown_renderer::port_is_object_safe_and_send_sync` is a compile-time check, and
`markdown_renderer::source_block_kind_orders_by_declaration` pins the order Kotlin's `Enum` compares by.

Row rule: a row exists for each Kotlin test whose subject is the `MarkdownRenderer` port or its Markdown adapter, or
whose assertions read `RenderedPage`, `SourceBlock`, `SourceBlockKind` or `RenderedSection` values from the port.
Every row is `deferred` unless it names a Rust test. The adapter is ported in plainbase-markdown (`flexmark_renderer.rs`);
a row that is still deferred says why. A test whose subject is a consumer
(selection resolver, route, link checker) is listed under "Left out". Em dashes in Kotlin test names are written as
` - `.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| test/frameworks/markdown/SourceRangesTest.kt | broken link occurrence ranges identify exact bytes instead of the paragraph or reference definition | `plainbase_markdown::source_tree::tests::broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition`; `plainbase_markdown::flexmark_renderer::tests::broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition` | Span projection in `source_tree.rs`; the `RenderedPage` half, same input and assertions, in `flexmark_renderer.rs`. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SourceRangesTest.kt | source ranges map rendered blocks and headings to raw UTF-8 bytes | `plainbase_markdown::source_tree::tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes`; `plainbase_markdown::flexmark_renderer::tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes` | Same BOM/frontmatter/body bytes through the renderer; exact JVM blocks, heading slices, absolute bounds, emitted attribute sets/counts, code attributes on pre, callout, tasks, table, thematic break, resolved reference and escaped script. |
| test/frameworks/markdown/SourceRangesTest.kt | each mapped rendered block has one source attribute across the supported block corpus | `plainbase_markdown::source_tree::tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus`; `plainbase_markdown::flexmark_renderer::tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus` | Same complete corpus through the renderer; exact JVM blocks, ordered full-document source attributes, block kinds, seven items, two HTML blocks, escaped div paragraph and unattributed generated TIP title. |
| test/frameworks/markdown/SourceRangesTest.kt | escaped HTML blocks preserve Flexmark core output and map container source spans | `plainbase_markdown::source_tree::tests::escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans`; `plainbase_markdown::flexmark_renderer::tests::escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans` | All six original source/raw-block pairs through the renderer; attributes removed before equality with JVM-generated flexmark core output from render/CoreOracle.java. |
| test/frameworks/markdown/SourceRangesTest.kt | escaped HTML comments carry source ranges across line endings and containers | `plainbase_markdown::source_tree::tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers`; `plainbase_markdown::html_writer::tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers` | Span projection in `source_tree.rs`; the HTML assertions run in `html_writer.rs` against the JVM page HTML. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SourceRangesTest.kt | literal source slices keep paragraph endings and distinguish fenced from indented code endings | `plainbase_markdown::source_tree::tests::literal_source_slices_keep_paragraph_endings_and_distinguish_fenced_from_indented_code_endings` | Ported against the span API in `source_tree.rs` with identical input and slices. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SourceRangesTest.kt | callout wrapper range retains its removed marker line | `plainbase_markdown::source_tree::tests::callout_wrapper_range_retains_its_removed_marker_line`; `plainbase_markdown::flexmark_renderer::tests::callout_wrapper_range_retains_its_removed_marker_line` | Same CRLF TIP source through the renderer; emitted callout attribute equals the single page blockquote block, whose raw slice retains the marker and body. |
| test/frameworks/markdown/SourceRangesTest.kt | callout body paragraph range retains the removed NOTE marker line | `plainbase_markdown::source_tree::tests::callout_body_paragraph_range_retains_the_removed_note_marker_line` | Ported against the span API in `source_tree.rs` and `callout_adapter.rs`. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SourceRangesTest.kt | leading-indented blockquote code starts no earlier than its blockquote | `plainbase_markdown::source_tree::tests::leading_indented_blockquote_code_starts_no_earlier_than_its_blockquote` | Ported against the span API in `source_tree.rs` with identical input. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SourceRangesTest.kt | leading-indented list item code starts no earlier than its list item | `plainbase_markdown::source_tree::tests::leading_indented_list_item_code_starts_no_earlier_than_its_list_item` | Ported against the span API in `source_tree.rs` with identical input. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SourceRangesTest.kt | fragment rendering keeps leading thematic breaks and setext headings as body Markdown | `plainbase_markdown::flexmark_renderer::tests::fragment_rendering_keeps_leading_thematic_breaks_and_setext_headings_as_body_markdown` | Same input and assertions through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SourceRangesTest.kt | fragment rendering escapes HTML and keeps link rewriting | `plainbase_markdown::flexmark_renderer::tests::fragment_rendering_escapes_html_and_keeps_link_rewriting` | Same input and assertions through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/RenderDeterminismTest.kt | determinism: $rel renders byte-identical (warm renderer vs a fresh one) (one dynamic test per fixture) | deferred | md-render-tests: the round plan assigns this whole-`RenderedPage` equality test to that follow-up renderer test job |
| test/frameworks/markdown/SectionPipelinePropertyTest.kt | sections partition the body: per-section word sequences match the oracle exactly | deferred | md-render-tests: the round plan assigns this property test to that follow-up renderer test job; the generator alphabet and case count must match the Kotest generator it uses |
| test/frameworks/markdown/ProductFixtureRenderTest.kt | should render the rooted asset URL when the product fixture in $source is indexed | deferred | Builds `IndexHarness`, which is not ported; the round plan defers it to the testkit job |
| test/frameworks/markdown/RenderCorpusPerfTest.kt | 1,000-page + 20-large corpus: render-at-index warm p95 < 300 ms (R14 policy) | deferred | Performance gate over `render`; the round plan records it in `refine-later.md` rather than as a gate |
| test/frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | not applicable | CommonMark rejects the unescaped `<` in this angle destination, so the input is a dialect difference. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass (one dynamic test per renderable `link-resolution.tsv` row) | `plainbase_markdown::flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class` | Same rows and assertions through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | renders every supported callout with a fixed accessible title | `plainbase_markdown::flexmark_renderer::tests::renders_every_supported_callout_with_a_fixed_accessible_title` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | recognizes marker-only, CRLF, and lazy-continuation callouts | `plainbase_markdown::flexmark_renderer::tests::recognizes_marker_only_crlf_and_lazy_continuation_callouts` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | keeps ordinary, unknown, later, escaped, entity, code, and defined-reference markers ordinary | `plainbase_markdown::flexmark_renderer::tests::keeps_ordinary_unknown_later_escaped_entity_code_and_defined_reference_markers_ordinary` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | renders checked, unchecked, nested, ordered, and loose task items with source text once | `plainbase_markdown::flexmark_renderer::tests::renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | preserves headings, links, nested callouts, and blocked-link behavior in one AST | `plainbase_markdown::flexmark_renderer::tests::preserves_headings_links_nested_callouts_and_blocked_link_behavior_in_one_ast` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | keeps duplicate heading ids, body text, references, and hostile HTML exact across callout containers | `plainbase_markdown::flexmark_renderer::tests::keeps_duplicate_heading_ids_body_text_references_and_hostile_html_exact_across_callout_containers` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | renders the same callout deterministically on repeated renders | `plainbase_markdown::flexmark_renderer::tests::renders_the_same_callout_deterministically_on_repeated_renders` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | raw <script> in Markdown is escaped to visible text, not live markup | `plainbase_markdown::flexmark_renderer::tests::raw_script_in_markdown_is_escaped_to_visible_text_not_live_markup` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | raw <img onerror=…> in Markdown is escaped to visible text | `plainbase_markdown::flexmark_renderer::tests::raw_img_onerror_in_markdown_is_escaped_to_visible_text` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | javascript: link renders inert (blocked_scheme, no href) | `plainbase_markdown::flexmark_renderer::tests::javascript_link_renders_inert_blocked_scheme_no_href` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | data: link renders inert (blocked_scheme, no href) | `plainbase_markdown::flexmark_renderer::tests::data_link_renders_inert_blocked_scheme_no_href` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | ftp: link renders inert - allowlist, not blocklist (a non-dangerous scheme is still blocked) | `plainbase_markdown::flexmark_renderer::tests::ftp_link_renders_inert_allowlist_not_blocklist_a_non_dangerous_scheme_is_still_blocked` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | core autolink <javascript:…> is routed through the allowlist and rendered inert | `plainbase_markdown::flexmark_renderer::tests::core_autolink_javascript_is_routed_through_the_allowlist_and_rendered_inert` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | reference-style javascript: link renders inert (no live href) | `plainbase_markdown::flexmark_renderer::tests::reference_style_javascript_link_renders_inert_no_live_href` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | reference-style data: link renders inert (no live href) | `plainbase_markdown::flexmark_renderer::tests::reference_style_data_link_renders_inert_no_live_href` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | reference-style image with javascript: target renders inert (no live src) | `plainbase_markdown::flexmark_renderer::tests::reference_style_image_with_javascript_target_renders_inert_no_live_src` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | inline Markdown image with javascript: target drops src (inert) | `plainbase_markdown::flexmark_renderer::tests::inline_markdown_image_with_javascript_target_drops_src_inert` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | mailto: autolink stays a live link (allowlist permits mailto) | `plainbase_markdown::flexmark_renderer::tests::mailto_autolink_stays_a_live_link_allowlist_permits_mailto` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | undefined reference `[TODO]` is literal text, not a routed (broken) link | `plainbase_markdown::flexmark_renderer::tests::undefined_reference_todo_is_literal_text_not_a_routed_broken_link` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | allowed-url with an embedded quote is href-escaped, no attribute break-out | `plainbase_markdown::flexmark_renderer::tests::allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/SanitizationTest.kt | http(s) autolink <https://example.com> stays live | `plainbase_markdown::flexmark_renderer::tests::http_s_autolink_https_example_com_stays_live` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter - the head is body content, no values parsed | `plainbase_markdown::flexmark_renderer::tests::trailing_space_opener_is_not_frontmatter_the_head_is_body_content_no_values_parsed` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | `plainbase_markdown::flexmark_renderer::tests::closer_is_accepted_by_the_detector_and_values_still_parse` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| test/frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | `plainbase_markdown::flexmark_renderer::tests::bom_prefixed_opener_is_detected_after_byte_3_and_frontmatter_is_recognized` | Ported through the adapter. Recorded in `ledger/markdown/markdown.md` |
| native:frameworks/markdown/SourceRangesNativeTest.kt | brokenLinkOccurrenceUsesStrictUtf8ByteBoundaries | `plainbase_markdown::source_tree::tests::broken_link_occurrence_uses_strict_utf8_byte_boundaries`; `plainbase_markdown::flexmark_renderer::tests::broken_link_occurrence_uses_strict_utf8_byte_boundaries` | Same BOM/frontmatter/multibyte source and exact link slice; the original C3 28 prefix suppresses data-pb-link-src through the renderer. |
| native:frameworks/markdown/SourceRangesNativeTest.kt | malformedUtf8DisablesRangesWhileReplacementRenderingRemainsAvailable | `plainbase_markdown::flexmark_renderer::tests::malformed_utf8_disables_ranges_while_replacement_rendering_remains_available` | Original before + C3 28 + after bytes; renderer HTML contains U+FFFD, blocks are empty and data-pb-src is absent. |
| native:frameworks/markdown/SourceRangesNativeTest.kt | validMultibyteUtf8RangeUsesByteOffsets | `plainbase_markdown::source_tree::tests::valid_multibyte_utf8_range_uses_byte_offsets` | Ported against the span API in `source_tree.rs` with identical input and slice. Recorded in `ledger/markdown/markdown.md` |
| native:frameworks/markdown/CalloutsTaskListsNativeTest.kt | native renderer handles callout task list and blocked link | `plainbase_markdown::flexmark_renderer::tests::native_renderer_handles_callout_task_list_and_blocked_link` | Same Markdown and assertions through the adapter, with the original single-page index. Recorded in `ledger/markdown/markdown.md` |

## Left out (subject is not the render port)

- `test/frameworks/markdown/SelectionResolverRenderedTest.kt`, two tests (`rendered block offsets narrow a multibyte selection`,
  `snapping to a rendered paragraph keeps its crlf`) and `native:frameworks/markdown/SelectionResolverRenderedNativeTest.kt`,
  one test (`renderedBlockOffsetsNarrowMultibyteSelection`): the subject is `SelectionResolver`, which takes
  `List<SourceBlock>` as input. Owned by the discussion unit.
- `test/domain/render/HeadingIdsGoldenTest.kt` and `test/domain/render/HeadingSluggerPropertyTest.kt`: the subject is
  `HeadingSlugger` (PB-SLUG-1), owned by the HeadingSlugger unit. `GoldenTsv.kt` is a helper.
- `test/frameworks/markdown/FrontmatterExtractionTest.kt`, all tests: the subject is `FrontmatterReader`; it never calls
  the renderer.

## Handed to owning units (not in this file)

These files reference the render types, but their assertions are about a consumer. Their rows belong in the ledger of
the unit that ports that consumer.

- `test/frameworks/ktor/` and `test/frameworks/mcp/` files that reference the render types by grep, for example
  `MarkdownRouteTest.kt` and `RestRedirectTest.kt` (route and MCP units). Their subjects are routes, not the port.
  `RestGoldenTest.kt:120` and `PreviewRouteTest.kt:53` only check that a `data-pb-src` attribute is present in route
  HTML; no route test asserts a `SourceBlock` byte range. `SelectionResolver*` tests take `SourceBlock` as input.
- `test/domain/service/` files that reference the render types by grep, for example through `IndexBuilder`,
  `IndexSnapshotAssembler`, `LinkChecker` or `WritePipeline` (service units; see `search.md` for the same list).
- Rows here are from test names and the first lines of each body. The unit that ports a test reads its body before
  porting it, and a row whose assertion turns out to be about a consumer moves to that consumer's ledger.

## Unit: HeadingSlugger

Ported in this unit: `HeadingSlugger` and `HeadingIdAllocator` (both in `HeadingSlugger.kt`). The allocator remembers
each candidate's next suffix; used ids are never released, so it skips only occupied ids and preserves the naive
probe's exact sequence with amortized linear work. There is no `HeadingSluggerTest.kt`; the slugger's own tests are
`HeadingIdsGoldenTest.kt` and `HeadingSluggerPropertyTest.kt`. No native test asserts slug output.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/render/HeadingIdsGoldenTest.kt | the golden corpus is fully transcribed (27 data rows) | heading_slugger::the_golden_corpus_is_fully_transcribed_27_data_rows | Reads `server/src/test/resources/golden/heading-ids.tsv` in place through `CARGO_MANIFEST_DIR`. The Kotlin helper `GoldenTsv.load` is ported as the test helpers `load_golden` and `unescape` |
| domain/render/HeadingIdsGoldenTest.kt | `[$group] "$text" -> $expected` (one generated test per golden row, 27) | heading_slugger::group_text_expected | One Rust test walks the 27 rows in file order with one allocator per group, as the Kotlin does; the assertion message carries each generated name |
| domain/render/HeadingSluggerPropertyTest.kt | slugify output is always NFC | heading_slugger::slugify_output_is_always_nfc | proptest, 1000 cases (Kotest's default iteration count), no fixed seed (Kotlin sets none). Generator: see the note below |
| domain/render/HeadingSluggerPropertyTest.kt | slugify output never contains U+0020 SPACE | heading_slugger::slugify_output_never_contains_u_0020_space | As above |
| domain/render/HeadingSluggerPropertyTest.kt | slugify output is never empty (fallback guarantees a non-empty id) | heading_slugger::slugify_output_is_never_empty_fallback_guarantees_a_non_empty_id | As above |
| domain/render/HeadingSluggerPropertyTest.kt | slugify output contains only kept code points (no disallowed categories survive) | heading_slugger::slugify_output_contains_only_kept_code_points_no_disallowed_categories_survive | As above; `allowedInOutput` is ported as the test helper `allowed_in_output` over `kt::character_get_type` |
| domain/render/HeadingSluggerPropertyTest.kt | slugify never splits a surrogate pair (output is always valid UTF-16) | not applicable | Rust `String` cannot contain lone surrogates; its UTF-16 encoding is valid by construction |
| domain/render/HeadingSluggerPropertyTest.kt | allocator never emits a duplicate for any input sequence | heading_slugger::allocator_never_emits_a_duplicate_for_any_input_sequence | Unchanged uniqueness property, 1000 cases, sequences of 0 to 20 strings; the memoized allocator shares one used-id set across all candidates; no fixed seed (Kotlin sets none); generator: see the note below |
| domain/render/HeadingSluggerPropertyTest.kt | U+0085 (NEL) is White_Space -> maps to space -> hyphen | heading_slugger::u_0085_nel_is_white_space_maps_to_space_hyphen | |
| domain/render/HeadingSluggerPropertyTest.kt | U+001C (FILE SEPARATOR) is NOT White_Space -> deleted, not hyphenated | heading_slugger::u_001c_file_separator_is_not_white_space_deleted_not_hyphenated | |
| domain/render/HeadingSluggerPropertyTest.kt | an NFD heading slugs to an NFC id (re + U+0301 union -> NFC reunion) | heading_slugger::an_nfd_heading_slugs_to_an_nfc_id_re_u_0301_union_nfc_reunion | |
| domain/render/HeadingSluggerPropertyTest.kt | step-6 final NFC composes a deletion-stranded mark (A ! + U+0301 -> a-acute) | heading_slugger::step_6_final_nfc_composes_a_deletion_stranded_mark_a_u_0301_a_acute | |
| frameworks/spike/ContractSmokeSpikeTest.kt | `SLUG spike [$group]: flexmark text of $headingMd == "$expectedText" -> $expectedId` (one per golden row) | deferred | Parses each heading with flexmark before slugging; needs the Markdown renderer and its heading-text collector. The slugger half is covered by heading_slugger::group_text_expected |
| domain/service/CanonicalUrlBuilderTest.kt | ancestor segments and the page slug are slugified; frontmatter slug overrides the stem | service::canonical_url_builder::tests::ancestor_segments_and_the_page_slug_are_slugified_frontmatter_slug_overrides_the_stem | Ported in the CanonicalUrlBuilder unit (`service/canonical_url_builder.rs`); its row is in `ledger/domain/service.md` |
| domain/service/CanonicalUrlBuilderTest.kt | a _folder.yaml slug override replaces the directory segment and is itself slugified | service::canonical_url_builder::tests::a_folder_yaml_slug_override_replaces_the_directory_segment_and_is_itself_slugified | As above |
| domain/service/CanonicalUrlBuilderTest.kt | empty slugification results fall back to the frozen literals: page / folder | service::canonical_url_builder::tests::empty_slugification_results_fall_back_to_the_frozen_literals_page_folder | As above; the fallbacks themselves are `HeadingSlugger::PAGE_FALLBACK` and `FOLDER_FALLBACK` |
| domain/service/CanonicalUrlBuilderTest.kt | redirect_from values convert through the same construction: strip .md, slugify segments | service::canonical_url_builder::tests::redirect_from_values_convert_through_the_same_construction_strip_md_slugify_segments | As above |
| acceptance/ForeverApiGoldenSuite.kt | PB-SLUG-1: the heading-ids golden corpus (27 data rows + corpus-size pin) | deferred | Runs the Kotest `HeadingIdsGoldenTest` class through `SelectedSuite` and requires at least 28 tests (:208). The Rust walks the 27 rows in heading_slugger::group_text_expected and pins the count in heading_slugger::the_golden_corpus_is_fully_transcribed_27_data_rows. The suite wrapper belongs to the acceptance harness |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [$group]: rendered HTML ids reproduce the frozen goldens (one per `heading-ids.tsv` group) | `plainbase_markdown::flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens` | Renders each golden group through the adapter and asserts the allocated ids and HTML `id` attributes. Recorded in `ledger/markdown/markdown.md` |
| frameworks/markdown/HeadingsListTest.kt | deploy-guide.md headings: document order, levels, and PB-SLUG-1 ids | `plainbase_markdown::flexmark_renderer::tests::deploy_guide_md_headings_document_order_levels_and_pb_slug_1_ids` | Same fixture and expected values through the adapter. Recorded in `ledger/markdown/markdown.md` |
| frameworks/markdown/HeadingsListTest.kt | PB-SLUG-1 text extraction keeps code-span / link / emphasis text and strips markup | `plainbase_markdown::flexmark_renderer::tests::pb_slug_1_text_extraction_keeps_code_span_link_emphasis_text_and_strips_markup` | Same input and expected values through the adapter. Recorded in `ledger/markdown/markdown.md` |

Property generator note. Kotest's `spicyStrings` is `Arb.string(0..12, spicy).merge(Arb.string(0..16, az))
.merge(Arb.string(0..12, printableAscii)).merge(Arb.string(0..10, Arb.codepoints()))`. The Rust strategy draws
the same four arms with weights 1, 1, 2, 4, reading each `merge` as an even choice (not verified against Kotest's
merge implementation). `printableAscii` is U+0020 to U+007E and `codepoints()` is 0 to U+10FFFF, both read from
the kotest-property 6.2.5 bytecode. `codepoints()` also yields lone surrogates, which a Rust `String` cannot hold,
so that arm draws scalar values only. Kotest's edge cases are not reproduced.

Other test files name the slugger only in comments or use it to build fixtures for another subject
(`FixtureIndexStub`, `TreeBuilderTest`, the collision tests of `CanonicalUrlBuilderTest`, `RestRoutingTest`,
`RestRedirectTest`, `WriteGoldenTest`). Their rows belong to those units' ledgers.

Rust tests with no Kotlin counterpart, expected values from the compiled Kotlin `HeadingSlugger` on JDK 25.0.4.1:
`heading_slugger::slugs_match_the_jdk_on_case_mapping_and_unassigned_code_points`,
`heading_slugger::greek_capital_sigma_slugs_like_the_jdk` (the JDK final-sigma rule, with controls where Unicode's
rule agrees), and `heading_slugger::unescape_matches_the_kotlin_golden_loader` (the ported `GoldenTsv` escapes).

Allocator regression tests with no Kotlin counterpart:

| Rust test | Evidence |
| --- | --- |
| `heading_slugger::allocator_matches_naive_probe` | Independent naive membership/probe oracle, 1000 generated sequences of 0 to 128 mixed `allocate` and `allocate_candidate` calls, fixed proptest seed `RngSeed::Fixed(20_261_114)`. Generator weights are 6 parts collision-fixture inputs, 2 parts those inputs with generated suffixes 0 to 4, and 1 part arbitrary spicy strings. |
| `heading_slugger::allocator_preserves_mixed_candidates_and_cloned_state` | 32 ordered cases in `tests/fixtures/heading-allocator.json`, count asserted. Pins interleaved base and pre-suffixed ids, empty candidates, Unicode NFC/NFD candidates, numeric/zero-padded suffixes and slug collisions; starts with `default` and checks an independent clone before every call. |
| `heading_slugger::allocator_repeated_text_scales_linearly` | Dev-profile `allocate` over prebuilt identical texts, minimum of 3 runs. Doubles n until t(n) >= 20 ms and requires t(4n) < 10 * t(n). Observed failing against the old production probe before memoization. |
