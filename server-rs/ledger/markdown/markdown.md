# Ledger: plainbase-markdown, package `markdown`

Paths are under `server/src/test/kotlin/com/plainbase/`. Rust tests are in
`crates/plainbase-markdown/src/frontmatter_reader.rs`, module `tests`.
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
| frameworks/markdown/FrontmatterExtractionTest.kt | composeDocument escapes newline/CR/tab in a scalar so the reader round-trips it EXACTLY | deferred | Requires composeDocument in plainbase-http, outside this job. Reader escape behavior alone is tested by flow_list_edges_and_escapes_keep_the_readers_literal_semantics |
| frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter: the head is body content, no values parsed | deferred | Requires FlexmarkRenderer and FixtureIndexStub for the HTML assertions. Reader assertions with identical inputs are in reader_half_of_bridge_inputs |
| frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | deferred | Same renderer blocker; reader assertions are in reader_half_of_bridge_inputs |
| frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | deferred | Same renderer blocker; reader assertions are in reader_half_of_bridge_inputs |
| frameworks/ktor/OkfDocumentInteropTest.kt | minimal.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Requires REST/raw-save harness and independent SnakeYAML oracle; reader assertion is in reader_projection_of_okf_interop_fixtures |
| frameworks/ktor/OkfDocumentInteropTest.kt | crlf.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader assertion is in reader_projection_of_okf_interop_fixtures |
| frameworks/ktor/OkfDocumentInteropTest.kt | bom.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader assertion is in reader_projection_of_okf_interop_fixtures |
| frameworks/ktor/OkfDocumentInteropTest.kt | rich.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader assertions are in reader_projection_of_okf_interop_fixtures |
| frameworks/ktor/OkfDocumentInteropTest.kt | malformed.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Requires REST/raw-save harness and independent SnakeYAML oracle; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | missing-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | empty-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | null-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | numeric-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | list-type.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | dotted-closer.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader assertion is in reader_projection_of_okf_interop_fixtures |
| frameworks/ktor/OkfDocumentInteropTest.kt | index.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | root-index.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | legacy-section.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | log.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader projection has no assertions in this case |
| frameworks/ktor/OkfDocumentInteropTest.kt | typed-log.md preserves authoritative bytes through reader admission and raw save regardless of format role | deferred | Same REST/raw-save and YAML oracle blockers; reader assertion is in reader_projection_of_okf_interop_fixtures |
| frameworks/ktor/TypedPageCreateTest.kt | typed punctuation Unicode and numeric-looking values are string scalars with verbatim bodies | deferred | Needs HTTP creation, composer, disk harness and independent YAML oracle; reader Unicode/escape behavior is covered separately |
| frameworks/objectstore/ObjectListReadCompletenessTest.kt | should publish bytes without identity as an unmaterialized page | deferred | Needs ObjectAbsenceWorld, object store polling, IndexBuilder and binding graph. Reader-only assertion with original draftBytes is in reader_projection_without_identity |
| domain/service/IndexBuilderFixtureTest.kt | one pass: each file read once, frontmatter values parsed once, and each page rendered once | deferred | Needs IndexHarness and real renderer/store/repositories to count actual rebuild calls; also recorded in the domain/service ledger |

No Kotlin tests are not applicable. Other FrontmatterReader references found in test/nativeTest are
fixture wiring for other subjects; those tests stay with their owning jobs and ledgers.

Rust-only coverage: generated_kotlin_flexmark_oracle_matches_values_shapes_and_order compares 6,306
generated inputs against the compiled Kotlin FrontmatterReader using flexmark 0.64.8, assertions off
for com.vladsch.flexmark. The retained Java generator and hex TSV are in the crate's tests/fixtures.
The dump covers plain continuation lines, comments, no-space colons, nested maps, block and flow lists,
quotes and escapes, duplicate keys and ordering, inner lenient closers, whitespace and line endings,
NUL and malformed UTF-8. Regenerate against rebuilt Kotlin classes after its pending flexmark fix.
The focused Rust-only tests additionally name these edge semantics explicitly.

## Source tree

`source_tree.rs` is Rust-only. It replaces the source-span and text-collection mechanics used by
`FlexmarkRenderer.kt`, rather than implementing that renderer or its HTML hooks. The rows below
rewrite the assigned tests against body-relative source spans. Original HTML, routing, invalid-byte
page handling and post-transformation callout assertions still require the renderer and adapter.
Rust tests in this section are in `crates/plainbase-markdown/src/source_tree.rs`, module `tests`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/markdown/SourceRangesTest.kt | broken link occurrence ranges identify exact bytes instead of the paragraph or reference definition | broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition | Exact source and occurrence slices ported. HTML attributes, fragment omission and invalid-byte page assertions deferred to md-render (FlexmarkRenderer) |
| frameworks/markdown/SourceRangesTest.kt | source ranges map rendered blocks and headings to raw UTF-8 bytes | source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes | Same BOM/frontmatter/body input; byte bounds, duplicate headings and literal heading slices ported. Full block spans also compared against the Java oracle (`span-oracle.tsv` row `source-ranges`), which replaces the flexmark AST and representative-start comparisons. HTML, callout and task rendering assertions deferred to md-render |
| frameworks/markdown/SourceRangesTest.kt | each mapped rendered block has one source attribute across the supported block corpus | each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus | Same source, seven items, two HTML blocks and list-paragraph exclusion ported. The block-kind coverage assertion is held by the exact `span-oracle.tsv` row `block-corpus`. Source-attribute equality, the escaped `<div>` paragraph and the callout title markup are deferred to md-render (writer from md-html, callout from md-callout) |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML blocks preserve Flexmark core output and map container source spans | escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans | All six exact source/raw-block pairs ported. Escaped HTML/core-output comparison deferred to md-render (it renders through `FlexmarkRenderer.render`; escaped HTML blocks are written by md-html) |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML comments carry source ranges across line endings and containers | escaped_html_comments_carry_source_ranges_across_line_endings_and_containers | All six exact source/raw-comment pairs ported. Attribute and escaped-output assertions deferred to md-render (escaped comment output written by md-html) |
| frameworks/markdown/SourceRangesTest.kt | literal source slices keep paragraph endings and distinguish fenced from indented code endings | literal_source_slices_keep_paragraph_endings_and_distinguish_fenced_from_indented_code_endings | Ported completely against span API with identical input and expected paragraph/code slices |
| frameworks/markdown/SourceRangesTest.kt | callout wrapper range retains its removed marker line | callout_wrapper_range_retains_its_removed_marker_line | Exact source wrapper span ported. Marker removal deferred to md-callout (CalloutAdapter), the emitted wrapper attribute to md-render |
| frameworks/markdown/SourceRangesTest.kt | callout body paragraph range retains the removed NOTE marker line | callout_body_paragraph_range_retains_the_removed_note_marker_line | Exact source paragraph span ported. The post-removal assertion is deferred to md-callout (CalloutAdapter) |
| frameworks/markdown/SourceRangesTest.kt | leading-indented blockquote code starts no earlier than its blockquote | leading_indented_blockquote_code_starts_no_earlier_than_its_blockquote | Identical input; code slice contained in quote slice |
| frameworks/markdown/SourceRangesTest.kt | leading-indented list item code starts no earlier than its list item | leading_indented_list_item_code_starts_no_earlier_than_its_list_item | Identical input; both code boundaries contained in item slice |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering keeps leading thematic breaks and setext headings as body Markdown | deferred | md-render: requires FlexmarkRenderer.render_fragment and the HTML writer (md-html); neither is implemented in this unit |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering escapes HTML and keeps link rewriting | deferred | md-render: requires the fragment HTML writer and LinkResolver integration in FlexmarkRenderer |
| frameworks/markdown/SourceRangesNativeTest.kt | brokenLinkOccurrenceUsesStrictUtf8ByteBoundaries | broken_link_occurrence_uses_strict_utf8_byte_boundaries | Identical valid-byte input and exact absolute occurrence slice ported. The invalid-byte page, which suppresses attributes only in the renderer, is deferred to md-render |
| frameworks/markdown/SourceRangesNativeTest.kt | malformedUtf8DisablesRangesWhileReplacementRenderingRemainsAvailable | deferred | md-render: SourceTree accepts a decoded str. Strict decode, replacement decode and suppression of all page ranges belong to FlexmarkRenderer |
| frameworks/markdown/SourceRangesNativeTest.kt | validMultibyteUtf8RangeUsesByteOffsets | valid_multibyte_utf8_range_uses_byte_offsets | Identical multibyte source, start/end and literal slice. The Rust reads the first top-level block rather than calling `single()`; that is equivalent, because a paragraph spanning the whole source leaves no room for another block and has no block children |

No assigned Kotlin test is not applicable. These tests are projections where stated, not evidence
that HTML integration or callout transformation has run.

Rust-only tests pin heading ends (empty ATX and nonempty ATX/setext), corrected heading text,
nested-heading section boundaries, empty sections and JVM end-whitespace, raw padded/multiline code
spans, source soft/hard breaks, undefined-reference text and routing omission, entity/NUL/HTML/autolink
text, raw inline/reference destinations, task-only items, single tilde pairs, nested closed and unclosed
fences, and literal code-block text. Numeric references decode outside code without flexmark's
`Arrays.toString(char[])` brackets; references, named entities and backslash escapes stay literal
inside code. The parser owns entity decoding and its six-hex/seven-decimal digit limits. The heading-end mutation replaced the adjusted
end with the parser end: `heading_ends_exclude_eols_and_nonempty_trailing_blanks` failed on
`# title  CRLF` versus `# title`, then passed after restoring the rule by editing.

The retained Java generator, inputs and UTF-8 hex TSV dumps live under
`crates/plainbase-markdown/tests/fixtures/source-tree/`. They contain 1,864 deduplicated spike outcomes
plus 76 focused cases, 1,940 full snapshots, asserted by the Rust test. Five additional span-only JVM cases freeze every block of the complex
Kotlin source fixtures in preorder. Each TSV is below 1 MB. The generator
runs flexmark 0.64.8 directly with assertions disabled, using the same parser options and collector
as the Kotlin renderer. Frontmatter is already sliced off in the corpus, and callout transformations
are excluded because they belong to their adapter. The 257 original mismatches are listed in
`excluded.tsv`, now with retained input references and individual reason classes. Its asserted 260
rows include three additional pulldown departures: a tab after a fence closer leaves the fence open,
NUL in a destination prevents link formation, and a shortcut reference before an ATX trailing tab
omits the broken-reference callback. Their exact cutover snapshots are in `pulldown-departures.tsv`.
A fourth pulldown departure has no fixture row: pulldown's label scanner counts vertical tab and form
feed as blank, so a label holding only those characters is neither a reference nor a reported broken
reference. `# [\f]` collects `[\f]` where flexmark collects `\f`, and a defined `[\f]: /u` does not
resolve.
The four minimal sequence-builder defects retain corrected heading text beside flexmark's value in
`corrected-headings.tsv`. The 45 rows in `corrected-text.tsv` retain full correct and flexmark
snapshots (40 differ, five already agree), including numeric references, literal code and digit-limit
cases. Supplementary numeric references additionally record flexmark's escaped UTF-16 surrogate units,
which the Java oracle's UTF-8 serializer otherwise replaces with question marks. Corrected heading
text changes the affected heading ids once at cutover, per the owner ruling. The numeric-reference
correction also changes link text and image alt text (`[&#65;](u)` collects `A`, flexmark `[A]`);
`numeric-reference:link` and `numeric-reference:image` now pin both values beside the Java oracle's
flexmark snapshots. Focused syntax rows use `source-syntax:` names and `source_syntax_*` tests.
The exclusion classes total 110 corrected defects, 136 dialect differences and 14 pulldown departures.
`cm:264` and `cm:637` retain CommonMark-correct Rust text as corrected defects; `cm:491#cr` is a
dialect difference because flexmark retains lone CR inside an angle destination while CommonMark
parses inline HTML.

Whole-document operations use heap-backed traversal, cached block ranges and heading/quote facts,
indexed source boundaries and reference-definition targets, and indexed broken-reference overlap.
Rust-only depth tests collect text, split sections and query every block at 50,000 blockquotes or
25,000 nested list items on a 2 MiB stack. Two-second debug regression bounds cover 440 KB of mixed
defined/broken references, nested headings with shared trailing blanks, many definitions and blocks,
deeply quoted links sharing a definition, deep container prefixes, and 60,000 heading snapshots.

Focused oracle rows also pin ATX spaces/tabs and closing hashes inside quotes and items, NUL in
text and both code forms, CommonMark blank reference labels, container-relative rule/HTML starts,
closed-fence ends before trailing blanks (including enclosing quote/list ends), quote paragraphs
after reference definitions with titles and CRLF, nested-list blank lines and tabs before soft breaks.
The direct lone-CR fence test fails structurally with the normalized parse copy removed; the setext
case additionally pins lone-CR heading parity.
HTML, heading ids, link-resolution outcomes and invalid UTF-8 page behavior are not compared here.
No port capability errors or thread-interruption catches occur in these pure parser/collector paths.
