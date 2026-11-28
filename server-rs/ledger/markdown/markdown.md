# Ledger: plainbase-markdown, package `markdown`

Paths are under `server/src/test/kotlin/com/plainbase/`. Reader tests are in `crates/plainbase-markdown/src/frontmatter_reader.rs`; renderer tests are in `crates/plainbase-markdown/src/renderer_tests.rs`.
Kotlin name punctuation is omitted in Rust names; em dashes in this table are rendered as colons.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/markdown/FrontmatterExtractionTest.kt | full §5.2 schema (deploy-guide.md): scalars, a flow list, and unknown keys preserved | full_5_2_schema_deploy_guide_md_scalars_a_flow_list_and_unknown_keys_preserved | Same assertions, reads the original demo fixture through CARGO_MANIFEST_DIR |
| frameworks/markdown/FrontmatterExtractionTest.kt | flow list `[a, b]` parses to a string list | flow_list_a_b_parses_to_a_string_list | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | block list (`- item` lines) parses to a string list | block_list_item_lines_parses_to_a_string_list | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | quoted scalars have matching quotes stripped (double and single) | quoted_scalars_have_matching_quotes_stripped_double_and_single | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | no frontmatter block (no-frontmatter.md) yields the empty frontmatter ({}) | no_frontmatter_block_no_frontmatter_md_yields_the_empty_frontmatter | Original demo fixture |
| frameworks/markdown/FrontmatterExtractionTest.kt | unknown keys are preserved (the map is whatever was parsed, not a fixed schema) | unknown_keys_are_preserved_the_map_is_whatever_was_parsed_not_a_fixed_schema | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | shallow-nested map leaks no nested key: `author:` then `  name:` keeps neither out-of-subset value | shallow_nested_map_leaks_no_nested_key_author_then_name_keeps_neither_out_of_subset_value | Same input and expected values, including the empty author scalar |
| frameworks/markdown/FrontmatterExtractionTest.kt | a block-scalar value (`desc: \|`) is outside the subset and dropped | a_block_scalar_value_desc_is_outside_the_subset_and_dropped | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | an anchored value (`base: &a x`) is outside the subset and dropped | an_anchored_value_base_a_x_is_outside_the_subset_and_dropped | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | flow list with a quoted comma `["a, b", c]` is not mis-split | flow_list_with_a_quoted_comma_a_b_c_is_not_mis_split | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | single-item block list collapses to a Scalar (documented list-shape wobble) | single_item_block_list_collapses_to_a_scalar_documented_list_shape_wobble | Same input and expected shape |
| frameworks/markdown/FrontmatterExtractionTest.kt | a two-item flow list of the same key yields a StringList (the diverging shape) | a_two_item_flow_list_of_the_same_key_yields_a_string_list_the_diverging_shape | Same input and expected shape |
| frameworks/markdown/FrontmatterExtractionTest.kt | inner `--- x` line closes the re-wrapped value parse early (documented degradation) | inner_x_line_closes_the_re_wrapped_value_parse_early_documented_degradation | Same input and expected dropped after key |
| frameworks/markdown/FrontmatterExtractionTest.kt | CRLF in a scalar value extracts cleanly (no stray \\r in the value) | crlf_in_a_scalar_value_extracts_cleanly_no_stray_r_in_the_value | Same input and expected values |
| frameworks/markdown/FrontmatterExtractionTest.kt | duplicate keys: last value wins | duplicate_keys_last_value_wins | Same input and expected value; required mutation falsifier |
| frameworks/markdown/FrontmatterExtractionTest.kt | composeDocument escapes newline/CR/tab in a scalar so the reader round-trips it EXACTLY | `index_frontmatter::compose_document_escapes_newline_cr_tab_in_a_scalar_so_the_reader_round_trips_it_exactly` | Ported in plainbase-testkit with the original inputs and exact title and slug assertions through the composer and page frontmatter reader. |
| frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter: the head is body content, no values parsed | renderer_tests::trailing_space_opener_is_not_frontmatter_the_head_is_body_content_no_values_parsed | Same input and expected values through the complete renderer. Reader assertions with identical inputs are also in reader_half_of_bridge_inputs |
| frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | renderer_tests::closer_is_accepted_by_the_detector_and_values_still_parse | Complete renderer integration now exercises the original input and assertions, including the domain slugger/resolver and event writer. |
| frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | renderer_tests::bom_prefixed_opener_is_detected_after_byte_3_and_frontmatter_is_recognized | Complete renderer integration now exercises the original input and assertions, including the domain slugger/resolver and event writer. |
| frameworks/ktor/OkfDocumentInteropTest.kt | minimal.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::minimal_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The type-only LF header yields Reference in the independent oracle and the reader. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | crlf.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::crlf_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | Checks the CRLF opener and absence of bare LF in the original. The oracle and reader yield Reference. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | bom.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::bom_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | Checks the UTF-8 BOM before the oracle and reader yield Reference. The ETag and saved bytes include the BOM. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | rich.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::rich_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | Both readers yield Operational Note. The reader projects Recovery notes and excludes by and nested. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | malformed.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::malformed_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle fails on the malformed YAML while the page remains readable and writable. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | missing-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::missing_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle parses the mapping, finds the Legacy title and no type, and refuses it as an OKF type. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | empty-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::empty_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle parses the empty string scalar and refuses it as an OKF type. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | null-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::null_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle checks the null scalar tag and refuses it as an OKF type. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | numeric-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::numeric_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle checks the integer scalar tag and refuses it as an OKF type. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | list-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::list_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle checks the sequence tag and refuses it as an OKF type. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | dotted-closer.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::dotted_closer_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The oracle returns the exact-fence refusal. The reader detects the legacy dotted closer and projects Reference. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | index.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::index_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle returns the exact-fence refusal for the headerless listing. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | root-index.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::root_index_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle finds `okf_version` `0.2` and no `type` node, and returns the expected type refusal. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | legacy-section.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::legacy_section_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle finds title `Guides` and no `type` node, and returns the expected type refusal. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | log.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::log_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle returns the exact-fence refusal for the headerless log. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/OkfDocumentInteropTest.kt | typed-log.md preserves authoritative bytes through reader admission and raw save regardless of format role | `okf_document_interop::typed_log_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role` | The independent oracle and reader both yield `History`. GET checks the original-byte ETag and PUT preserves the full edited bytes. |
| frameworks/ktor/TypedPageCreateTest.kt | typed punctuation Unicode and numeric-looking values are string scalars with verbatim bodies | `typed_page_create::typed_punctuation_unicode_and_numeric_looking_values_are_string_scalars_with_verbatim_bodies` | All six type values produce the original bytes and hash. The YAML oracle and product reader check the string scalar, and the body survives strict UTF-8 decoding verbatim. |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should publish bytes without identity as an unmaterialized page | `object_list_read_completeness::should_publish_bytes_without_identity_as_an_unmaterialized_page` | The original draft bytes parse without an id and are read once during rebuild. The draft publishes and binds as unmaterialized, A retires, and the new draft and surviving anchor are the only checkpoint rows. The narrower reader witness remains in `reader_projection_without_identity`. |
| domain/service/IndexBuilderFixtureTest.kt | one pass: each file read once, frontmatter values parsed once, and each page rendered once | `index_builder_runs::one_pass_each_file_read_once_frontmatter_values_parsed_once_and_each_page_rendered_once` | Counts classified reads, frontmatter parses, and renders through the real demo-docs rebuild. Checks per-path read and render multiplicity and the total parse count against the published pages. |

No Kotlin tests are not applicable. Other FrontmatterReader references found in test/nativeTest are
fixture wiring for other subjects; those tests stay with their owning jobs and ledgers.

Rust-only coverage: generated_kotlin_flexmark_oracle_matches_values_shapes_and_order compares 6,306
generated inputs against the compiled Kotlin FrontmatterReader using flexmark 0.64.8, assertions off
for com.vladsch.flexmark. The retained Java generator and hex TSV are in the crate's tests/fixtures.
The dump covers plain continuation lines, comments, no-space colons, nested maps, block and flow lists,
quotes and escapes, duplicate keys and ordering, inner lenient closers, whitespace and line endings,
NUL and malformed UTF-8. Regenerate against rebuilt Kotlin classes after its pending flexmark fix.
The focused Rust-only tests additionally name these edge semantics explicitly.

## Renderer

Every row runs through the public `PulldownRenderer::new` API and the existing domain ports.
The reader and its fixtures are unchanged. No JVM differential, classifier or frozen render corpus remains.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter: the head is body content, no values parsed | `renderer_tests::trailing_space_opener_is_not_frontmatter_the_head_is_body_content_no_values_parsed` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | `renderer_tests::closer_is_accepted_by_the_detector_and_values_still_parse` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | `renderer_tests::bom_prefixed_opener_is_detected_after_byte_3_and_frontmatter_is_recognized` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SourceRangesTest.kt | broken link occurrence ranges identify exact bytes instead of the paragraph or reference definition | `renderer_tests::broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SourceRangesTest.kt | source ranges map rendered blocks and headings to raw UTF-8 bytes | `renderer_tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes` | RED span list: parser heading/list/rule EOLs, indented code starts at text, callout paragraph starts after marker. Pins all 18 ordered blocks; original byte and HTML hook assertions retained. |
| frameworks/markdown/SourceRangesTest.kt | each mapped rendered block has one source attribute across the supported block corpus | `renderer_tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus` | RED adjusted JVM spans replaced by 22 exact parser blocks. Seven items, two HTML blocks, ordered attributes, kinds and generated title unchanged. |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML blocks preserve Flexmark core output and map container source spans | `renderer_tests::escaped_html_blocks_map_container_source_spans` | RED newline before </p>. Six original inputs and raw slices retained; direct HTML expectations use parser LF normalization and final newline, replacing the deleted core oracle. |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML comments carry source ranges across line endings and containers | `renderer_tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers` | Six original inputs and exact raw slices retained. Direct parser HTML pins, escaped carrier paragraph and single matching source attribute; no oracle dependency. |
| frameworks/markdown/SourceRangesTest.kt | literal source slices keep paragraph endings and distinguish fenced from indented code endings | `renderer_tests::literal_source_slices_keep_paragraph_endings_and_distinguish_fenced_from_indented_code_endings` | RED indented code excludes indentation and quote prefixes. Three code slices re-pinned; paragraph EOL, fenced slice and code count four unchanged. |
| frameworks/markdown/SourceRangesTest.kt | callout wrapper range retains its removed marker line | `renderer_tests::callout_wrapper_range_retains_its_removed_marker_line` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SourceRangesTest.kt | callout body paragraph range retains the removed NOTE marker line | `renderer_tests::callout_body_paragraph_range_starts_after_the_note_marker_line` | RED paragraph no longer contains NOTE. Pins callout body plus EOL; wrapper test separately retains its marker. |
| frameworks/markdown/SourceRangesTest.kt | leading-indented blockquote code starts no earlier than its blockquote | `renderer_tests::leading_indented_blockquote_code_starts_no_earlier_than_its_blockquote` | Original input and assertions retained (exactly one container and one code block; byte bounds) through PulldownRenderer. |
| frameworks/markdown/SourceRangesTest.kt | leading-indented list item code starts no earlier than its list item | `renderer_tests::leading_indented_list_item_code_starts_no_earlier_than_its_list_item` | Original input and assertions retained (exactly one container and one code block; byte bounds) through PulldownRenderer. |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering keeps leading thematic breaks and setext headings as body Markdown | `renderer_tests::fragment_rendering_keeps_leading_thematic_breaks_and_setext_headings_as_body_markdown` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering escapes HTML and keeps link rewriting | `renderer_tests::fragment_rendering_escapes_html_and_keeps_link_rewriting` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SourceRangesNativeTest.kt | brokenLinkOccurrenceUsesStrictUtf8ByteBoundaries | `renderer_tests::broken_link_occurrence_uses_strict_utf8_byte_boundaries` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SourceRangesNativeTest.kt | malformedUtf8DisablesRangesWhileReplacementRenderingRemainsAvailable | `renderer_tests::malformed_utf8_disables_ranges_while_replacement_rendering_remains_available` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SourceRangesNativeTest.kt | validMultibyteUtf8RangeUsesByteOffsets | `renderer_tests::valid_multibyte_utf8_range_uses_byte_offsets` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders every supported callout with a fixed accessible title | `renderer_tests::renders_every_supported_callout_with_a_fixed_accessible_title` | RED missing caution hook: trailing backslash leaves the CAUTION marker ordinary. Four callouts, literal CAUTION plus body, and corresponding section text pinned. |
| frameworks/markdown/CalloutsTaskListsTest.kt | recognizes marker-only, CRLF, and lazy-continuation callouts | `renderer_tests::recognizes_marker_only_crlf_and_lazy_continuation_callouts` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps ordinary, unknown, later, escaped, entity, code, and defined-reference markers ordinary | `renderer_tests::keeps_ordinary_markers_and_recognizes_case_insensitive_shadowed_alerts` | RED ordinary-marker assertion: lowercase and definition-shadowed NOTE now produce two callouts. Ordinary markers still checked; obsolete definition href assertion removed. |
| frameworks/markdown/CalloutsTaskListsTest.kt | preserves headings, links, nested callouts, and blocked-link behavior in one AST | `renderer_tests::preserves_headings_links_nested_callouts_and_blocked_link_behavior_in_one_ast` | RED one newline versus three before Nested body. Section text re-pinned; IDs, links, nested callout and section membership unchanged. |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps duplicate heading ids, body text, references, and hostile HTML exact across callout containers | `renderer_tests::keeps_duplicate_heading_ids_body_text_references_and_hostile_html_exact_across_callout_containers` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders the same callout deterministically on repeated renders | `renderer_tests::renders_the_same_callout_deterministically_on_repeated_renders` | Original input and assertions retained through PulldownRenderer. |
| nativeTest/frameworks/markdown/CalloutsTaskListsNativeTest.kt | native renderer handles callout task list and blocked link | `renderer_tests::native_renderer_handles_callout_task_list_and_blocked_link` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | raw <script> in Markdown is escaped to visible text, not live markup | `renderer_tests::raw_script_in_markdown_is_escaped_to_visible_text_not_live_markup` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | raw <img onerror=…> in Markdown is escaped to visible text | `renderer_tests::raw_img_onerror_in_markdown_is_escaped_to_visible_text` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | javascript: link renders inert (blocked_scheme, no href) | `renderer_tests::javascript_link_renders_inert_blocked_scheme_no_href` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | data: link renders inert (blocked_scheme, no href) | `renderer_tests::data_link_renders_inert_blocked_scheme_no_href` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | ftp: link renders inert : allowlist, not blocklist (a non-dangerous scheme is still blocked) | `renderer_tests::ftp_link_renders_inert_allowlist_not_blocklist_a_non_dangerous_scheme_is_still_blocked` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | core autolink <javascript:…> is routed through the allowlist and rendered inert | `renderer_tests::core_autolink_javascript_is_routed_through_the_allowlist_and_rendered_inert` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | reference-style javascript: link renders inert (no live href) | `renderer_tests::reference_style_javascript_link_renders_inert_no_live_href` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | reference-style data: link renders inert (no live href) | `renderer_tests::reference_style_data_link_renders_inert_no_live_href` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | reference-style image with javascript: target renders inert (no live src) | `renderer_tests::reference_style_image_with_javascript_target_renders_inert_no_live_src` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | inline Markdown image with javascript: target drops src (inert) | `renderer_tests::inline_markdown_image_with_javascript_target_drops_src_inert` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | mailto: autolink stays a live link (allowlist permits mailto) | `renderer_tests::mailto_autolink_stays_a_live_link_allowlist_permits_mailto` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | undefined reference `[TODO]` is literal text, not a routed (broken) link | `renderer_tests::undefined_reference_todo_is_literal_text_not_a_routed_broken_link` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | allowed-url with an embedded quote is href-escaped, no attribute break-out | `renderer_tests::allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/SanitizationTest.kt | http(s) autolink <https://example.com> stays live | `renderer_tests::http_s_autolink_https_example_com_stays_live` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders checked, unchecked, nested, ordered, and loose task items with source text once | `renderer_tests::renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once` | Observed RED before re-pinning `outer opennested done` to `outer open\nnested done`. Block START/END and Rule add one newline only when section text is nonempty and lacks a trailing newline; inline tags and captured image children add no separators. Undefined [x] stays literal; checkbox/accessibility assertions unchanged. Final dev gate passed. |
| frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | `renderer_tests::reference_destinations_remain_inert_and_escaped_without_changing_source_markers` | RED no broken-link class for pointy definition containing <. Removed angle delimiters from its fixture so CommonMark accepts it; all original Kotlin assertions retained. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [$group]: rendered HTML ids reproduce the frozen goldens | `renderer_tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens` | Unchanged 27 frozen rows in 23 groups, read in place. ID assertions retained; exact frozen heading text additionally checked. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass | `renderer_tests::link_bridge_row_row_no_link_renders_as_outcome_class` | Unchanged 32 renderable frozen rows read in place, same outcomes and href/src/escaping assertions. Kotlin skips empty and raw-space targets. |
| frameworks/markdown/RenderDeterminismTest.kt | determinism: $rel renders byte-identical (warm renderer vs a fresh one) | `renderer_tests::pipeline_tests::determinism_rel_renders_byte_identical_warm_renderer_vs_a_fresh_one` | Harvested unchanged whole-RenderedPage warm/fresh equality; all 41 demo pages, explicit count added. |
| frameworks/markdown/HeadingsListTest.kt | deploy-guide.md headings: document order, levels, and PB-SLUG-1 ids | `renderer_tests::deploy_guide_md_headings_document_order_levels_and_pb_slug_1_ids` | Original input and assertions retained through PulldownRenderer. |
| frameworks/markdown/HeadingsListTest.kt | PB-SLUG-1 text extraction keeps code-span / link / emphasis text and strips markup | `renderer_tests::pb_slug_1_text_extraction_keeps_code_span_link_emphasis_text_and_strips_markup` | RED 62 versus 61: parser heading span includes EOL. Only byte end re-pinned; text, level and id unchanged. |
| frameworks/markdown/SectionPipelinePropertyTest.kt | sections partition the body: per-section word sequences match the oracle exactly | `renderer_tests::pipeline_tests::sections_partition_the_body_per_section_word_sequences_match_the_oracle_exactly` | Harvested renderer-independent word/boundary acceptance oracle unchanged; generator widened to nested list, code, quote, table and Rule inputs. 1000 cases (Kotest's default iteration count) with fixed seed 0x50424d44. The widened generator observed fused-word RED (`aaanested` versus `aaa`, `nested`) before repair; the final dev gate passed. |
| frameworks/markdown/SelectionResolverRenderedTest.kt | rendered block offsets narrow a multibyte selection | `renderer_tests::pipeline_tests::rendered_block_offsets_narrow_a_multibyte_selection` | Harvested unchanged narrowed selection, exact authoritative multibyte slice and body offset assertions. |
| frameworks/markdown/SelectionResolverRenderedTest.kt | snapping to a rendered paragraph keeps its crlf | `renderer_tests::pipeline_tests::snapping_to_a_rendered_paragraph_keeps_its_crlf` | Harvested unchanged snapped-selection and CRLF assertions; no re-pin needed. |
| nativeTest/frameworks/markdown/SelectionResolverRenderedNativeTest.kt | renderedBlockOffsetsNarrowMultibyteSelection | `renderer_tests::pipeline_tests::rendered_block_offsets_narrow_multibyte_selection` | Harvested unchanged native entry point to the same selection assertion. |
| frameworks/markdown/ProductFixtureRenderTest.kt | should render the rooted asset URL when the product fixture in $source is indexed | not ported here | Ported in the testkit as `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_scripts_local_product_run_mjs_is_indexed`, `product_fixture_render::should_render_the_rooted_asset_url_when_the_product_fixture_in_src_shell_product_fixture_rs_is_indexed`. See [the testkit ledger](../testkit/markdown.md). The full Kotlin test name includes `in $source`. |
| frameworks/markdown/RenderCorpusPerfTest.kt | 1,000-page + 20-large corpus: render-at-index warm p95 < 300 ms | replaced | Replaced by `renderer_scales_linearly_on_calibrated_dev_profile_inputs` in `tests/renderer_linearity.rs`, executed serially in dev over 15 calibrated families, with seven separate 256 KiB-stack cases in `deeply_nested_markdown_renders_on_a_bounded_stack`. This is not an exact corpus benchmark port. Release ran all 74 functional contracts on the final bytes; timing compiled with --no-run only, with `cfg_attr(not(debug_assertions), ignore = "dev-profile calibrated timing; release timing not qualified")`. Release timing is not qualified. |

### Harvest and supplemental coverage

At harvest, the sources contained 51 renderer tests here and 57 in the read-only abandoned test worktree,
including eight macro-expanded blocked-link tests in each. There are 49 identical names and 59 names
in their union. The two trailing-tab names describe one logical test; the corrected current test wins.
Retained: 45 current tests plus five unique pipeline/selection tests from the abandoned worktree.
Added: six missing source-range ports from the old source-tree/writer tests, plus nine focused
supplemental tests. The abandoned differential, classifiers and snapshot machinery were not harvested.
`seeded_flexmark_differential_rejects_new_unclassified_differences` exercised the abandoned flexmark differential and its minimized-difference snapshots, which have no counterpart under contract-only parity.
`minimized_differences_keep_exact_values_trees_and_owners` exercised the abandoned flexmark differential and its minimized-difference snapshots, which have no counterpart under contract-only parity.
The abandoned worktree and branch were not modified.

Coverage after replacing the mutable source tree with the event writer:
- JVM visitor and tree restoration comparison: `renderer_contracts_hold_for_controls_fixed_seed_and_arbitrary_bytes` checks that rendered links and images match reported outcomes in order. Tree restoration is not applicable because the writer consumes events.
- Cached versus direct link text: not applicable. A single event pass replaced the cache, separate collector, and tree restoration.
- Cached nested-image text: `image_alt_swallows_child_links_and_reports_outer_links_in_start_order` checks one outer image report,
  its exact alt text, and link order for a badge link wrapping an image.
- Inherited departures and corrected source-tree projections: not applicable. The old emulation and its oracle fields were removed.
- Source-tree field projection: not applicable. It was a helper for the removed oracle, with no assertions of its own.
- Exact i32 boundary for link and block ranges: deferred. The synthetic-offset resolver seam is gone, and the public
  renderer would need input near the 2 GiB limit to exercise that boundary. The event writer uses one checked offset
  calculation for blocks and broken-link occurrences, and disables ranges when the source length exceeds the limit.
- The other old source-tree, callout-adapter and HTML-writer unit tests exercise deleted internals.
  Their Kotlin-observable assertions are represented in the renderer table above; redundant tree identity,
  emulation snapshots and frozen non-contract markup have no surviving production counterpart.

Focused tests in `renderer_tests`:
- `renderer_tests::heading_supplement_keeps_realistic_text_levels_and_ids`: all 22 supplement cases; the frozen 27 heading rows
  are additionally checked by the retained bridge, with exact text, 23 groups and no changed golden file.
- `renderer_tests::extended_autolinks_follow_url_email_boundary_and_trimming_rules`: 43 URL/email grammar and trimming cases, including cache-interval, backward-email-lookahead, malformed-prefix resume and email-precedence regressions.
- `renderer_tests::footnotes_use_case_folded_labels_and_do_not_enter_link_reports`: SS and sharp-s share number 1.
- `renderer_tests::definition_lists_single_tilde_and_caution_keep_their_hooks`: attributed dl/dt/dd, single tilde, and caution === body.
- `renderer_tests::fragment_footnotes_stay_literal_without_page_ids`: observed RED when CommonMark resolved a footnote-looking
  reference as an ordinary link with footnotes off; the event loop now keeps that fragment occurrence literal.
- `renderer_tests::autolinks_skip_code_links_images_and_html_and_keep_heading_text`: exclusions, nested angle link, heading ID.
- `renderer_tests::image_alt_swallows_child_links_and_reports_outer_links_in_start_order`: one image element/report for nested alt,
  and outer badge link before image.
- `renderer_tests::decoded_destinations_titles_and_image_alt_are_escaped_once`: parser-decoded target and escaped title, alt and diagnostics.
- `renderer_tests::rendered_sections_pass_through_the_domain_splitter`: both original demo pages through SectionSplitter, all seven
  frozen search rows unchanged, including body and heading path. No search golden was edited or re-pinned.

`renderer_tests::nested_images_render_on_a_small_stack_in_bounded_time` was RED with one link instead of 30,000. The new renderer
swallows children of image alt, so only the outer image is resolved and reported. Re-pinned that count alone;
alt text and bounded-stack/time assertions remain.
`renderer_tests::trailing_atx_heading_tab_stays_out_of_heading_html_and_text` was RED with byte end 4 instead of 3.
It retains exact text `a` and inner HTML `a`; its direct HTML expectation now pins range 0-4.
`renderer_tests::sections_split_at_nested_headings_and_trim_section_end_whitespace` was RED with U+001C retained in the preamble and
U+0085 removed from body. Its expectation now follows str::trim_end; heading IDs and preamble membership are unchanged.
Malformed UTF-8 replacement tests keep their original expectations by reusing the domain decoder.

### Cutover differences

Accepted parser behavior: parser spans (including EOLs), callout body ranges after the marker, indented-code
ranges beginning at code text and normalized HTML text line endings. Section collection inserts one newline at
block START/END and unpaired Rule when text is nonempty and not already newline-terminated. Inline tags do not
split words; image capture consumes child events before section dispatch. Heading text remains outside sections;
preamble membership, empty heading sections and final str::trim_end are unchanged. Non-frozen markup follows the event writer. Heading ID behavior may move for the approved heading-collection defects,
angle autolinks, decoded entities, padded code spans, tabs before soft breaks, defined footnote labels, single-tilde
text and parser/non-UTF-8 differences. This records the approved categories, not an independent classification.

Autolink probes were RED for an NBSP boundary (no match) and an entity-like `&frac12;` suffix (retained in target). The scanner now uses the domain whitespace helper and recognizes alphanumeric entity names. The 43-case table includes both fixes and the cache-interval regressions.

New syntax: footnotes, definition lists, single-tilde strikethrough, case-insensitive alerts, bare URLs and email
links. `git@github.com:org/repo.git` links the email portion. A trailing backslash prevents an alert marker from
becoming a callout; a shadowing reference definition no longer prevents it. Destinations are CommonMark-decoded.
Search reindex, discussion-derived-state truncate, HTTP cache behavior and frontend re-pins belong to cutover.
An old tab may receive `422 invalid_anchor` for a passage comment until it reloads.

| Cutover case | Rendered behavior | Disposition |
| --- | --- | --- |
| Numeric email domain labels | Bare text such as `python@3.12`, `lodash@4.17.21` or `checkout@v4.1.1` now renders as a `mailto:` link because the GFM email grammar accepts a numeric last domain label. | Plan-conformant: bare emails are enabled by owner ruling. Recorded as an observable cutover difference. |

### Current Rust-only renderer coverage

The final serial dev crate gate passed 88 library tests, 74 independent functional contract tests in
`tests/renderer_contracts.rs` and one separate timing test, with zero failures, ignored tests or filtered tests.
The contracts check source/block agreement, valid byte ranges, text attribution, heading ids, link occurrence
ranges, ranges-off behavior and safe markup/escaping. Every positive run used pinned seed
`0x50424d4420261114`, with 4096 generated Markdown and 4096 arbitrary-byte cases per seed, the complete
58/58 generated reachability floor, 95 deterministic controls and seven depth cases on 256 KiB stacks.
Fresh-seed evidence on the final bytes is limited to the final serial dev crate gate and the four watched-probe
recovery GREENs below; no fresh-seed claim is made for other positive runs.

| Run | Fresh seed | Observed result |
| --- | --- | --- |
| Final serial dev crate gate | `0x6a8c991c4832bf68` | 88 library, 74 independent functional and one timing test passed |
| Watched probe A: injected `onclick` | `0xca20f7b0514b5cc9` | Named escaping I7 failure, then exact restoration and recovery GREEN |
| Watched probe B: active `href` on a broken link | `0x2c953b24ce5d5b9e` | Named links I7 failure, then exact restoration and recovery GREEN |
| Watched probe C: unescaped `data-pb-link-target` | `0xf8bd4f0573710416` | Named escaping I7 failure, then exact restoration and recovery GREEN |
| Watched probe D: neutralized definition-list alphabet tokens | `0xdbdfa7b461735db7` | Named generated-floor failure for all six DefinitionList start/end kinds, then exact restoration and recovery GREEN |

All four watched faults failed `renderer_contracts_hold_for_controls_fixed_seed_and_arbitrary_bytes` on the
final bytes before exact restoration. The independent regressions include 16 block-entry/Rule rows, nine inline
controls and one heading-attribution row in `section_boundaries`; 12 public-renderer autolink rows plus adversarial
parser/byte checks in `autolink_cache`; 27 page/fragment image rows with matching parser-reach and exact-expectation
rows in `image_capture`; and three `static_hooks` tests for all five callout labels, checkbox accessibility and
footnote definitions represented by the existing SourceBlockKind::Blockquote. This coverage is separate from
the independent heading comparison.

Timing acceptance is `renderer_scales_linearly_on_calibrated_dev_profile_inputs` in
`tests/renderer_linearity.rs`: all 15 families, including `backward-email-lookahead`, passed in dev. It measures
minimum-of-three complete renders of prebuilt inputs, starts at at least 64 KiB, doubles to at least 20 ms within
a 4 MiB base cap, and requires t(4n) < 10 * t(n). Release passed all 74 functional contracts on the final bytes and compiled the timing
binary with --no-run only. Its release-only disposition is
`cfg_attr(not(debug_assertions), ignore = "dev-profile calibrated timing; release timing not qualified")`;
the runtime dev-profile assertion remains in the timing body. Release timing was not executed or qualified.

### Final independent heading comparison

Run 02 is the preserved baseline. Run 04 is the final independent heading comparison on the final bytes,
using the frozen tools with unchanged cohorts and inputs. Both report the totals below. Run 04 records
`raw_comparison_only`, exit 1 for enumerated differences rather than an execution failure, zero failures,
zero position errors and zero within-run source changes. Run 03 performed the same comparison before the fixes
and also matched the baseline.

Compared baseline renderer SHA-256: fabbf5987e42b085fbc2077f1a69c4d8566dab0f503a47cd2a241403c4746e9d.
51-entry qualification manifest: 51 entries, comprising 47 Markdown crate inputs plus the workspace
Cargo.toml and Cargo.lock, the domain markdown_renderer.rs port and the shared golden/search/sections.tsv.
Paths are relative to the repository root.

| File | SHA-256 |
| --- | --- |
| server-rs/Cargo.lock | c37356d2410a5112bc6e9cdd2b349acda80676017ccc3b89c7b8b5af9f8a4c48 |
| server-rs/Cargo.toml | b214d3d2cf6ba182081932cffa381a1d0f5e7f535e4e48804752971cd274476b |
| server-rs/crates/plainbase-domain/src/render/markdown_renderer.rs | 6daf4b5542af97cae54a837b3cdb68b60fc2e71e215d0f0dac5db74ba33fb312 |
| server-rs/crates/plainbase-markdown/Cargo.toml | 0a2cbb148f294e4045c5d303f82087d99535f995f2d25f98e494377e2a9d48fa |
| server-rs/crates/plainbase-markdown/src/autolink.rs | ce8dc6b01a69cad3220366500d3ebd1ff7a39b6f9ac0258667a86e1f04e768d6 |
| server-rs/crates/plainbase-markdown/src/frontmatter_reader.rs | ee2d338df1eebd245b431b55a31e3c3ec6716d27e2124ab2bf5b08b23c72f467 |
| server-rs/crates/plainbase-markdown/src/lib.rs | aade411d9b3d5a39db86b93ae6f08ad522512858a2a6368369e695d04fdf5624 |
| server-rs/crates/plainbase-markdown/src/pulldown_renderer.rs | a47bec8616daff29e70fb57fe68322014f1c91519608a35235d41f600d8f1781 |
| server-rs/crates/plainbase-markdown/src/renderer_tests.rs | 5fb79c7e43d66f5a2fb64cba6f85dd30e5ff81a1a8169620d5851fb236778789 |
| server-rs/crates/plainbase-markdown/tests/fixtures/FrontmatterOracle.java | e7d02baf1762e4a04c9ff43a9cdd150e111e89b01511269d076010d93bca1069 |
| server-rs/crates/plainbase-markdown/tests/fixtures/frontmatter-oracle.tsv | c682d63c9d10a20298a823198d38b9d2fa91c6e75256bbae0257aeeba5aff455 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/alphabet.tsv | af1a11907b0ab4da97afe66ca5f848f353d725f504cc53fd9609bae937eb9604 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/autolink-cache.tsv | 0e0cd25cc12e90eeda83d67fe81f0857dd77ced128738e0edb07a35eb5c5adf2 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/autolinks.tsv | ab2144f2412ea032b07ce602b7ab0b5aad57f637b727e2c0a4e2de5ccf1f5f9f |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/corpus.tsv | 9991450ffebbbcd9ad8526e9b83a975144ef37bb6e68bb0c7229e356a60ea4c8 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/depth.tsv | 079d51ef02dc21e0ec47f1e78c1ef3580d4f4320a4be6fdd6310bc1d1ca57d55 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/features.tsv | 16808b77536a786d48dbb08c98d3d59925748b12c06e6d073823a24dad9ba08d |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/floor.txt | 424bdf95ff701337357367cfb490dbe6fdd2ccc3d86f6d815de7c232bd205e66 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/frontmatter.tsv | fc8caf35f346bde1040722b1061044a11fc971f383a85d1fe64370128ec8c680 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/headings.tsv | c5fc12de5200485d8af849006ced804a505327099140a2d0bd517182ded9e8e3 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/image-capture-expected.tsv | 770f4b326a4a207db71cf1b35fc59c5d8541a54fe2adea7bd0b0d8fbcc273207 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/image-capture-inputs.tsv | 2f9d15579522c63382af3097bdf42efa0b5912643fb4d8d567f97f6376301e97 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/image-capture-reach.tsv | 0e21f9618623236c5bd37664edd3f24eb944ff148e07eafd8258db7e0aaf2bd1 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/index.tsv | f19899cf83422606a9c37f4323da55f95c15dd520fd8a5119fd36cd75ecc9372 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/invalid.tsv | f604fed4c4ca24b34ab92ded28d07d8d4ae1734ac9745be6f9024318368aff35 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/linearity.tsv | a44325de994756f1288df833eb987df1377aa256909785f22a7001d157606e2d |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/range-oracles.tsv | a6ab5cfe15be66b6197c042c23187cc35e4ceadcc569c01f885176292e511497 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/scanner.tsv | a5291fd0f526dba055d6d98043444d54b83a4e7c1ec94b0027b34dbbc6e39875 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/section-attribution.tsv | fd7f69eeae74932f9059215e830070402c0fe8e6bef3690bc69ca9d937092596 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/section-block-entry.tsv | afc0b156a3319faceaa880ed20126c826c10e9c758d05bfd1ce4246d4b322caa |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/section-inline.tsv | e6e97f201c76e2852e3a207620704d8e024fb60e3946a2ceb00b97d20d321846 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer-contracts/static-hooks.tsv | e6f865cae6a6c4fd78d3099c2f51bbcf6fafc3164f0bc7c2d58e03a9fc3e94a1 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/autolinks.tsv | fcccae1ac8a196331069b7bca5c7035a5fc41d7bef0bbc952a9fc5ff0d465586 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/blocks.tsv | 6a8f7c5a40a6ddd2d71eb995ee3ab254f97edfcb6fbdcdfe1ce5d90f01a889e2 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/callout-note-body.md | a5e129399750a2cfb01fac69cd4abcc95115ed4762e42c9a9c30ecb0c688ee36 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/headings.tsv | f7f8ac3f4cc447073a111b51afb70bf007f407aaf7bfe89308547c68744ba91e |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/hooks.tsv | 05cae3c5611a75b52fe16abb9182d44a5cf2382df3737762b83c06032b47ded1 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/html-blocks.tsv | 3f946768f097609049f7c80be99203a338470d331bcfa6eec2e0df25a8cef7cb |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/html-comments.tsv | 9665732c0a720d9593ec2a99124af0150b425371c42b338441cf91ebf46ab4ad |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/indented-item-code.md | 6176238479fb410762c3768a1b0fcebf8b8ebfc11fb0f9246aaa5b25e54800b0 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/indented-quote-code.md | f2f5d22d03c6379d2502dde94c4f480199374f1c43cc09e73e3361c469dd5771 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/inputs.tsv | 021e1ada3aae16c6b890eb0d6af4fa051faac3d37bac3c498555c56d330062ee |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/invalid.tsv | 34649f064ed4e1ec30f22194558db76ea4b5cb3e395f7f50736c3437d00018e3 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/literal-slices.md | 30526e32c14019ad6c9cb0bb76592b3d5c3bd7a53e78c02d081f5c8f2015bd4d |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/native-multibyte.md | 273cbfe12c929bcd3514974ee2d065e50a5a2f3a88dfeebd420e8e804f1881ab |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/page-id.txt | 9a71ffe553f006d4270f562b26ee0a9a6545c41ec18c6a46773006b04486ee38 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/ranges-inputs.tsv | f3393ced189bfb430c1ad381d1960c538a9735eeb41e5cd1bf4820b1aea1dde2 |
| server-rs/crates/plainbase-markdown/tests/fixtures/renderer/selection.md | bb47f5c5f4b16e57a39b33cff8534f57f49534dfb9ecc49c4542b139b196c3c0 |
| server-rs/crates/plainbase-markdown/tests/renderer_contracts.rs | 0ce228d8c9419f213a6d504ccec241487c8c9aa4ab94bfacd78deec4f6dce163 |
| server-rs/crates/plainbase-markdown/tests/renderer_linearity.rs | 8c011d8ef9d047cadc3b86a02d0cbc51e8028dc9e932c84506b2f4e95c6fefd6 |
| server/src/test/resources/golden/search/sections.tsv | efc9fb7046d2fbfd02f419af7243bbb620e5091eee21c34860167a4a0da60fde |

Run 02 summary.json SHA-256: 28b596db26c8c7183541280b39e7ff04baeac834c3a633f4c5cf8a9cc6bf3461.
Run 04 summary.json SHA-256: c4697b2d8166f0c9efaa38bcd9228a034d356fb394ce8096c14247309c1a90ec.
Run 02 and run 04 byte-identical differences.jsonl SHA-256: 5535d329aa0c99f7b5dae4e256cdf070cf7b2f49b234281069e1debe885fedae.

| Cohort | Files/groups compared | JVM/Rust headings | Files with differences | Ordinal differences | Sequence edit blocks | Disposition |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Tracked | 136 files | 583/583 | 1 | 1 | 1 | Owner-accepted ADR bracket-text case |
| Supplement | 22 files | 22/22 | 2 | 2 | 2 | Prelisted numeric character reference and padded code span cases |
| Frozen golden | 23 groups | 27/27 | 0 | 0 | 0 | All ordered tuples match |
| Widened third-party | 300 files | 7,344/7,344 | 47 | 194 | 173 | Report-only |
| Total | 481 files/groups | 7,976/7,976 | 50 | 197 | 176 | No unknown tracked/supplement difference |

The sole tracked difference is heading ordinal 8 (zero-based), source byte 11255, in
docs/decisions/0011-multi-root-document-directories.md:158. Both sides have level 3 and id
d3---historical-superseded-urls-were-docsrootpath-with-a-query-preserving-301-for-legacy-paths.
JVM text: `D3 - HISTORICAL, SUPERSEDED URLs were /docs/{root}/{path}, with a query-preserving 301 for legacy paths`.
Rust text: `D3 - [HISTORICAL, SUPERSEDED] URLs were /docs/{root}/{path}, with a query-preserving 301 for legacy paths`.
The owner accepted only this observed text-only bracket case, with level, id and URL unchanged.

The two supplement differences remain at level 2. For the numeric character reference in
`## Copyright &#169; 2026`, JVM text is `Copyright [©] 2026` and Rust text is `Copyright © 2026`, both with id
`copyright--2026`. For the code span containing a space on either side of a, JVM text is `The  a  span` with id
`the--a--span`; Rust text is `The a span` with id `the-a-span`. The other 20 supplement tuples match.
The 194 third-party ordinal differences and 173 sequence edit blocks remain report-only; ordinal differences
and sequence edit blocks are separate views, not additive counts. Classification and admission remain none.

The frozen baseline run 02-to-run 04 verifier exited 0 with valid integrity, checking 481 reports per side. The JVM reference
was stable for all 481 documents, and the full ordered Rust (level,text,id) sequences were equal between runs:
zero tuple changes, zero count changes, zero newly wrong fields and no missing or extra headings.
Verifier SHA-256: 484d2ac8e1d1fa977a7ea00f304159e51f0c65442bf79063b3140dee699a4fe4.
Result SHA-256: 5dc1ad9707620dec4706dd970d99802f345d85e7e6a63e54bbe0bedc6deeb423.
This heading comparison does not independently validate href resolution or all renderer behavior.

## OKF raw type edits

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/OkfDocumentInteropTest.kt | raw author saves can add and remove type without changing honored identity or nested metadata | `okf_document_interop::raw_author_saves_can_add_and_remove_type_without_changing_honored_identity_or_nested_metadata` | The index discovers the ID from `rich.md`. Both GETs by that ID return 200 and supply the ETag for the matching PUT. Removing and restoring the type each returns 200 and leaves the exact submitted bytes, including the authored ID and nested metadata, on disk. |
