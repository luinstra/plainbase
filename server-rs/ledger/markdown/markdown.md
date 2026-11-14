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
| frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter: the head is body content, no values parsed | flexmark_renderer::tests::trailing_space_opener_is_not_frontmatter_the_head_is_body_content_no_values_parsed | Same input and expected values through the complete renderer. Reader assertions with identical inputs are also in reader_half_of_bridge_inputs |
| frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | flexmark_renderer::tests::closer_is_accepted_by_the_detector_and_values_still_parse | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | flexmark_renderer::tests::bom_prefixed_opener_is_detected_after_byte_3_and_frontmatter_is_recognized | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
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
| frameworks/markdown/SourceRangesTest.kt | broken link occurrence ranges identify exact bytes instead of the paragraph or reference definition | broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition; flexmark_renderer::tests::broken_link_occurrence_ranges_identify_exact_bytes_instead_of_the_paragraph_or_reference_definition | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SourceRangesTest.kt | source ranges map rendered blocks and headings to raw UTF-8 bytes | source_tree::tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes; callout_adapter::tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes; `flexmark_renderer::tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes` | Same BOM/frontmatter/body bytes through the renderer; exact JVM blocks, heading slices, absolute bounds, emitted attribute sets/counts, code attributes on pre, callout, tasks, table, thematic break, resolved reference and escaped script. |
| frameworks/markdown/SourceRangesTest.kt | each mapped rendered block has one source attribute across the supported block corpus | source_tree::tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus; callout_adapter::tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus; `flexmark_renderer::tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus` | Same complete corpus through the renderer; exact JVM blocks, ordered full-document source attributes, block kinds, seven items, two HTML blocks, escaped div paragraph and unattributed generated TIP title. |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML blocks preserve Flexmark core output and map container source spans | source_tree::tests::escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans; callout_adapter::tests::callout_html_blocks_and_comments_keep_the_same_nodes_and_slices; `flexmark_renderer::tests::escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans` | All six original source/raw-block pairs through the renderer; attributes removed before equality with JVM-generated flexmark core output from render/CoreOracle.java. |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML comments carry source ranges across line endings and containers | source_tree::tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers; callout_adapter::tests::callout_html_blocks_and_comments_keep_the_same_nodes_and_slices; html_writer::tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers | All six exact source/raw-comment pairs and full JVM page/fragment HTML assertions ported. The HTML writer checks source attributes and escaped continuation container markers for LF/CRLF quotes and callouts against HtmlWriterOracle.java. Adapter tests retain original comment node identities and slices after marker removal. |
| frameworks/markdown/SourceRangesTest.kt | literal source slices keep paragraph endings and distinguish fenced from indented code endings | literal_source_slices_keep_paragraph_endings_and_distinguish_fenced_from_indented_code_endings | Ported completely against span API with identical input and expected paragraph/code slices |
| frameworks/markdown/SourceRangesTest.kt | callout wrapper range retains its removed marker line | callout_wrapper_range_retains_its_removed_marker_line; `flexmark_renderer::tests::callout_wrapper_range_retains_its_removed_marker_line` | Same CRLF TIP source through the renderer; emitted callout attribute equals the single page blockquote block, whose raw slice retains the marker and body. |
| frameworks/markdown/SourceRangesTest.kt | callout body paragraph range retains the removed NOTE marker line | callout_body_paragraph_range_retains_the_removed_note_marker_line | Exact source paragraph span ported in source_tree; callout_adapter::tests::callout_body_paragraph_range_retains_the_removed_note_marker_line now checks the same paragraph after marker removal |
| frameworks/markdown/SourceRangesTest.kt | leading-indented blockquote code starts no earlier than its blockquote | leading_indented_blockquote_code_starts_no_earlier_than_its_blockquote | Identical input; code slice contained in quote slice |
| frameworks/markdown/SourceRangesTest.kt | leading-indented list item code starts no earlier than its list item | leading_indented_list_item_code_starts_no_earlier_than_its_list_item | Identical input; both code boundaries contained in item slice |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering keeps leading thematic breaks and setext headings as body Markdown | flexmark_renderer::tests::fragment_rendering_keeps_leading_thematic_breaks_and_setext_headings_as_body_markdown | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering escapes HTML and keeps link rewriting | flexmark_renderer::tests::fragment_rendering_escapes_html_and_keeps_link_rewriting | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SourceRangesNativeTest.kt | brokenLinkOccurrenceUsesStrictUtf8ByteBoundaries | broken_link_occurrence_uses_strict_utf8_byte_boundaries; `flexmark_renderer::tests::broken_link_occurrence_uses_strict_utf8_byte_boundaries` | Same BOM/frontmatter/multibyte source and exact link slice; the original C3 28 prefix suppresses data-pb-link-src through the renderer. |
| frameworks/markdown/SourceRangesNativeTest.kt | malformedUtf8DisablesRangesWhileReplacementRenderingRemainsAvailable | `flexmark_renderer::tests::malformed_utf8_disables_ranges_while_replacement_rendering_remains_available` | Original before + C3 28 + after bytes; renderer HTML contains U+FFFD, blocks are empty and data-pb-src is absent. |
| frameworks/markdown/SourceRangesNativeTest.kt | validMultibyteUtf8RangeUsesByteOffsets | valid_multibyte_utf8_range_uses_byte_offsets | Identical multibyte source, start/end and literal slice. The Rust reads the first top-level block rather than calling `single()`; that is equivalent, because a paragraph spanning the whole source leaves no room for another block and has no block children |

No assigned Kotlin test is not applicable. These tests are projections where stated, not evidence
that full-page HTML integration has run. Callout transformation is now covered separately below.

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
`crates/plainbase-markdown/tests/fixtures/source-tree/`. They contain 1,868 deduplicated spike outcomes
plus 156 focused cases, 2,024 full snapshots, asserted by the Rust test. Five additional span-only JVM cases freeze every block of the complex
Kotlin source fixtures in preorder. Each TSV is below 1 MB. The generator
runs flexmark 0.64.8 directly with assertions disabled, using the same parser options and collector
as the Kotlin renderer. Frontmatter is already sliced off in the corpus, and callout transformations
are excluded because they belong to their adapter. The original mismatches are listed in
`excluded.tsv`, now with retained input references and individual reason classes. The four `cm:636`
line-ending variants remain in `inputs-2.tsv` and are again listed as corrected
sequence-builder defects: Rust omits the hard break's spaces before an indented line. Its asserted 302
rows include three additional pulldown departures: a tab after a fence closer leaves the fence open,
NUL in a destination prevents link formation, and a shortcut reference before an ATX trailing tab
omits the broken-reference callback. Their exact cutover snapshots are in `pulldown-departures.tsv`.
A fourth pulldown departure has no fixture row: pulldown's label scanner counts vertical tab and form
feed as blank, so a label holding only those characters is neither a reference nor a reported broken
reference. `# [\f]` collects `[\f]` where flexmark collects `\f`, and a defined `[\f]: /u` does not
resolve.
The four minimal sequence-builder defects retain corrected heading text beside flexmark's value in
`corrected-headings.tsv`. The 95 rows in `corrected-text.tsv` retain full correct and flexmark
snapshots (86 differ, nine already agree), including each hard break's last source character without
gap-filled syntax, numeric references, literal code and digit-limit cases. Supplementary numeric
references additionally record flexmark's escaped UTF-16 surrogate units,
which the Java oracle's UTF-8 serializer otherwise replaces with question marks. Corrected heading
text changes the affected heading ids once at cutover, per the owner ruling. The numeric-reference
correction also changes link text and image alt text (`[&#65;](u)` collects `A`, flexmark `[A]`);
`numeric-reference:link` and `numeric-reference:image` now pin both values beside the Java oracle's
flexmark snapshots. Focused syntax rows use `source-syntax:` names and `source_syntax_*` tests.
The exclusion classes total 163 corrected defects, 132 dialect differences and 7 pulldown departures.
The four `test:callout-ordinary` line-ending variants are corrected defects under ruling (b),
matching callout's `lowercase` and `unknown` cases: flexmark appends a stray closing bracket,
rather than recognizing different Markdown syntax. The separate top-level `[!NOTE ]` case in
`reference-text-departures.tsv` is a ruling-(a) dialect difference: Rust collects `!NOTE ` while
flexmark collects `!NOTE`. Both exact values and the input are pinned by
`callout_adapter::tests::source_tree_reference_text_departures_keep_flexmark_values_beside_rust_values`.
It needs a collected-text fixture because section end-trimming hides that trailing space.
`cm:264` retains CommonMark-correct Rust text as a corrected defect. All four `cm:637` line-ending
variants are corrected defects: flexmark's sequence builder fills the backslash syntax before the
hard break's line ending and retains the next line's indentation. Rust collects neither and keeps
only the break's last source character, LF for LF or CRLF and CR for lone CR. The HTML writer
independently lists next-line indentation as
`B2h-bs-cr-lead`. `cm:491#cr` is a
dialect difference because flexmark retains lone CR inside an angle destination while CommonMark
parses inline HTML.

Whole-document operations use heap-backed traversal, cached block ranges and heading/quote facts,
indexed source boundaries and reference-definition targets, and indexed broken-reference overlap.
Rust-only depth tests collect text, split sections and query every block at 50,000 blockquotes or
25,000 nested list items on a 2 MiB stack. Two-second debug regression bounds cover 440 KB of mixed
defined/broken references, nested headings with shared trailing blanks, many definitions and blocks,
deeply quoted links sharing a definition, deep container prefixes, 60,000 heading snapshots, and
2,000 hard breaks and multi-line code spans behind 100 quote prefixes plus 50,000 hard breaks in one
paragraph without prefixed lines. Hard-break preparation no longer scans paragraphs or prefixes:
each collected break reads only its final byte. The paragraph-segmentation memo and both
hard-break-only helpers were removed; code spans retain their shared container-prefix model.

Focused oracle rows also pin ATX spaces/tabs and closing hashes inside quotes and items, NUL in
text and both code forms, CommonMark blank reference labels, container-relative rule/HTML starts,
closed-fence ends before trailing blanks (including enclosing quote/list ends), quote paragraphs
after reference definitions with titles and CRLF, nested-list blank lines and tabs before soft breaks.
The direct lone-CR fence test fails structurally with the normalized parse copy removed; the setext
case additionally pins lone-CR heading parity.
HTML, heading ids, link-resolution outcomes and invalid UTF-8 page behavior are not compared here.
No port capability errors or thread-interruption catches occur in these pure parser/collector paths.

Block starts follow flexmark's column model of container prefixes. Each blockquote and list item
records where its content starts on its marker line and the columns its continuation lines consume.
A tab that a prefix consumes only partly stays in the block, so a thematic break or HTML block starts
at that tab, and a list or item starts at its marker even when pulldown starts it at the line ending
or quote marker before the tab. Text collection follows these flexmark rules. Undefined references keep
their brackets as direct link or image-reference text, and inside an undefined full reference's text,
but drop them inside an inline image or emphasis there. An undefined image reference drops its `![`.
A multi-line code span's continuation lines lose their container prefixes and keep the remaining
indentation with tabs expanded. A blank table cell keeps its first source character. ATX heading text
nodes end where the heading text does, so a trailing tab or a closing sequence after a tab stays out of
the heading HTML. Collected hard breaks contribute only their last source character, LF for LF or
CRLF and CR for a lone CR, regardless of container prefixes, indentation, earlier text or position
on their line. Flexmark's
sequence builder can fill skipped syntax, prefixes and indentation before the break's last character;
Rust corrects that corruption just as it corrects inserted delimiters elsewhere. Rust also omits the
next line's indentation after a backslash break. This collected-text rule is independent of the HTML
writer's image-alt rule below.

Each rule has `source-syntax:` rows in `inputs-4.tsv`, generated by the committed oracle. Forty added
hard-break rows cover leading indentation, later paragraphs, breaks on their own line, heading and
link text, CR/LF/CRLF, and the four `cm:637` variants. The new corrected-value test first failed on the
unchanged production code: the quoted setext heading collected `a  \nb` rather than `a\nb`. Existing
guards for a break opening a paragraph or following an indented backslash-break line still hold and
remain. The unrelated undefined-reference guards also remain. Gap-fill cases use corrected-defect
pins, while CRLF-only cases use JVM equality; block starts, omitted brackets, multi-line code spans, empty cells and ATX
clipping remain unchanged.

A three-way comparison of JVM, unchanged and fixed snapshots over 700,000 random documents (container
prefixes with tabs in front of rules, HTML blocks and lists, and inline brackets, images, code spans and
breaks in containers) left one document that matched before and differs now, and the earlier match
was accidental: an undefined image reference ending a quoted line keeps `][r]` in flexmark through the
sequence builder, and the earlier text omitted every reference inside the enclosing link. Before the
column model, 14 percent of the container documents had a block
start that was not flexmark's; afterwards none did.

The focused hard-break generator produced 11,408 documents. With `textcmp2.py` removing the already
recorded backslash-continuation indentation class, 8,020 match the JVM and 3,388 differ. Of those,
3,357 are the recorded corrected class: sequence-builder recovery of hard-break syntax, prefixes or
indentation. HardLineBreak.collectText itself contributes only the final source character in both
implementations, so no CRLF-only hard-break difference remains. After the gap-fill
normalizations, 31 documents remain unchanged from the prior revision: 30 list-item indentation/code
content dialect differences (the class recorded by `cm:312` and `cm:313`) and one code blank-line
handling departure (`g3b:10606`, the class recorded by `cm:649`). No unrecorded class remains.
The supplied md-html harness retains 72 JVM differences over 1,074 rows, with zero regressions.
Comparing both revisions with IDs allocated from their own collected headings also leaves those
1,074 rows and all 1,126 committed writer rows unchanged. Across the 20 committed page-projection
rows, only `H-hard-break` changes HTML, solely its heading id from `a---b` to `a-b`; every fragment
is unchanged. The writer's image-alt hard-break behavior is unchanged.

The last-character correction first failed `unprefixed_crlf_hard_breaks_match_jvm_text` on both
unprefixed space and backslash CRLF breaks: Rust collected `a\r\nb`, beside the frozen JVM `a\nb`.
The test passes after the collector change. Searching every fixture TSV for CRLF/hard-break causes
found 61 exclusion rows; every listed row was rerun. Eleven newly matching rows were removed from
both `excluded.tsv` (313 to 302) and `corrected-text.tsv` (106 to 95):
`source-syntax:break-unprefixed-crlf`, `source-syntax:break-unprefixed-backslash-crlf`,
`test:setext-hard#crlf`, `test:setext-backslash#crlf`, `test:link-nested#crlf`,
`test:link-nested#mixed`, `cm:16#crlf`, `cm:226#crlf`, `cm:633#crlf`, `cm:635#crlf`, and
`cm:638#crlf`. Twelve retained gap-fill snapshots were regenerated from Rust output, and 50 retained
exclusion reasons now state the last-character rule. The other lists retain their counts:
`render/source-tree-departures.tsv` five to five, `callout/text-departures.tsv` four to four,
`callout/corrected-text.tsv` eleven to eleven, `corrected-headings.tsv` four to four,
`reference-text-departures.tsv` one to one, and `pulldown-departures.tsv` three to three.
The frozen JVM oracle rows remain unchanged. The generator and md-html harness were rerun against
`65a0eb34`; the 1,126 writer rows stay unchanged, and the sole HTML change in the 20 page projections
remains the `H-hard-break` heading id.

## Callout adapter

`CalloutAdapter.kt` is implemented in `callout_adapter.rs`. Its public API is `CalloutType`
(`wire_value`, `title`), `CalloutMetadata::{of,type_of}`, `CalloutAdapter::apply`, and
`CalloutNodeRenderer::{new,render,open,close}`. Metadata owns an insertion-ordered map keyed by stable arena
node IDs. The parser-library renderer factory and handler registration become a direct renderer
constructor; `render` returns false for ordinary quotes so the HTML writer delegates to its core
blockquote path. It invokes the supplied child writer once for recognized quotes, uses only fixed
type/title strings and numeric source bounds, and leaves the generated title unattributed.
`render` is `open`, the children, then `close`; the iterative HTML writer calls `open` on entry and
`close` from a deferred frame, so the newline check before `</div>` has one implementation.
The wrapper closes with `</div>` without a newline. `supported-wrappers.html` is the JVM renderer's
output projected onto wrappers/titles, excluding body paragraphs and the final document newline;
`fragment.html` likewise pins the adapter output before document finalization. md-html must preserve
the inter-element whitespace: consecutive callouts meet at `</div><div class="pb-callout" ...`,
and a following paragraph meets at `</div><p ...`. A document-final newline is a separate writer concern.

The two dedicated callout rows in the Source tree table are completed against the same input
fixtures in `callout_adapter::tests`. The broader SourceRangesTest rows above also have adapter-only projections;
their renderer halves now run in `flexmark_renderer::tests`, as the rows above state.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders every supported callout with a fixed accessible title | `html_writer::tests::renders_every_supported_callout_with_a_fixed_accessible_title`; flexmark_renderer::tests::renders_every_supported_callout_with_a_fixed_accessible_title | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | recognizes marker-only, CRLF, and lazy-continuation callouts | `html_writer::tests::recognizes_marker_only_crlf_and_lazy_continuation_callouts`; flexmark_renderer::tests::recognizes_marker_only_crlf_and_lazy_continuation_callouts | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps ordinary, unknown, later, escaped, entity, code, and defined-reference markers ordinary | flexmark_renderer::tests::keeps_ordinary_unknown_later_escaped_entity_code_and_defined_reference_markers_ordinary | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | preserves headings, links, nested callouts, and blocked-link behavior in one AST | flexmark_renderer::tests::preserves_headings_links_nested_callouts_and_blocked_link_behavior_in_one_ast | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps duplicate heading ids, body text, references, and hostile HTML exact across callout containers | flexmark_renderer::tests::keeps_duplicate_heading_ids_body_text_references_and_hostile_html_exact_across_callout_containers | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders the same callout deterministically on repeated renders | `html_writer::tests::renders_the_same_callout_deterministically_on_repeated_renders`; flexmark_renderer::tests::renders_the_same_callout_deterministically_on_repeated_renders | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| nativeTest/frameworks/markdown/CalloutsTaskListsNativeTest.kt | native renderer handles callout task list and blocked link | flexmark_renderer::tests::native_renderer_handles_callout_task_list_and_blocked_link | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |

The task-list-only test does not exercise callouts and is now ported by the HTML writer below. No assigned
callout test is not applicable. There are no input validation exceptions, port failures, catch sites
or interruption arms in this file. The adapter uses UTF-8 offsets internally, explicitly consumes
CR, LF or CRLF, and accepts only the exact uppercase marker alternatives with ASCII spaces/tabs
and at most one final backslash. Defined references win over markers. Byte offsets do not reach
the wire from recognition; source ranges remain unchanged for the later renderer.

Rust-only coverage includes all marker acceptance/refusal classes, removal of marker inline nodes
and empty paragraphs, preserved node identities and body links/headings/HTML, source-free fragment
markup, core delegation, and a JVM oracle over 58 frozen inputs. The real compiled Kotlin adapter
with flexmark 0.64.8 produced `callout/oracle.tsv`; `CalloutOracle.java` beside it documents regeneration.
All 58 frozen recognition decisions match. Eleven corrected text cases retain Rust and JVM values in
`corrected-text.tsv`: stray brackets from resolved/unresolved reference collection, decoded numeric
entities, and literal entities inside code. Four additional inherited source-tree text differences
are pinned, rather than hidden, in `text-departures.tsv`: trailing soft-break space omission, spaces
inside unresolved reference labels, and a quote-prefixed continuation title consumed by pulldown as
part of a definition but kept as paragraph text by flexmark (whose text also has the stray closing
bracket), plus hard-break syntax spaces that flexmark's sequence builder fills before the line
ending. Recognition agrees in all four; the source-tree parser and collector were not changed by
this adapter. `hard-body-break` keeps Rust's corrected `one\ntwo` beside flexmark's `one  \ntwo`.

The six definition-first inputs cover adjacent and blank-separated paragraphs, a continuation title,
lone CR, a list item and a nested quote. All remain ordinary quotes, matching flexmark's requirement
that the first child be a paragraph: a reference definition is a block child even though SourceTree
does not store a node for it. An unrelated definition after the marker paragraph still permits the
callout in both implementations. The sorted definition-start accessor uses `partition_point` over
the half-open range from the quote start to its first child's start.

Traversal is iterative. Each quote checks only its own first paragraph and inline children, plus an
O(log d) lookup among d definition spans, with no per-item scan of a document-wide collection.
Total adaptation is O(n + q log d) for n nodes and q quotes (constant lookup cost when d is zero).
The depth test uses 50,000 nested quotes on a 2 MiB thread, including text/section collection after
adaptation. The size regression test adapts 50,000 callouts with a two-second debug bound.

Mutation evidence: retaining all marker-line inline children made
`callout_adapter::tests::marker_line_inline_nodes_are_unlinked_before_collecting_body_text` fail
its child-start boundary assertion (one test executed, one failed). The removal predicate was then
restored by editing before the final crate gates.

Regression evidence: adding the six definition-first rows before the guard produced six recognition
failures; the after-marker control already matched. The JVM-generated wrapper projection and the
fragment expectation both failed on Rust's extra closing-tag newline before its removal. The
top-level reference-space test failed with Rust `!NOTE ` against flexmark `!NOTE` before recording
the dialect value. Reclassifying the four ordinary-quote variants failed the old 110/136 class tally
before updating it to 114/132. The final fixture assertions retain all 58 recognition rows, 11
corrected text rows, three inherited text departures and one top-level collected-text departure.

## HTML writer

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/markdown/SanitizationTest.kt | raw <script> in Markdown is escaped to visible text, not live markup | `html_writer::tests::raw_script_in_markdown_is_escaped_to_visible_text_not_live_markup`; flexmark_renderer::tests::raw_script_in_markdown_is_escaped_to_visible_text_not_live_markup | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | raw <img onerror=…> in Markdown is escaped to visible text | `html_writer::tests::raw_img_onerror_in_markdown_is_escaped_to_visible_text`; flexmark_renderer::tests::raw_img_onerror_in_markdown_is_escaped_to_visible_text | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | javascript: link renders inert (blocked_scheme, no href) | flexmark_renderer::tests::javascript_link_renders_inert_blocked_scheme_no_href | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | data: link renders inert (blocked_scheme, no href) | flexmark_renderer::tests::data_link_renders_inert_blocked_scheme_no_href | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | ftp: link renders inert : allowlist, not blocklist (a non-dangerous scheme is still blocked) | flexmark_renderer::tests::ftp_link_renders_inert_allowlist_not_blocklist_a_non_dangerous_scheme_is_still_blocked | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | core autolink <javascript:…> is routed through the allowlist and rendered inert | flexmark_renderer::tests::core_autolink_javascript_is_routed_through_the_allowlist_and_rendered_inert | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | reference-style javascript: link renders inert (no live href) | flexmark_renderer::tests::reference_style_javascript_link_renders_inert_no_live_href | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | reference-style data: link renders inert (no live href) | flexmark_renderer::tests::reference_style_data_link_renders_inert_no_live_href | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | reference-style image with javascript: target renders inert (no live src) | flexmark_renderer::tests::reference_style_image_with_javascript_target_renders_inert_no_live_src | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | inline Markdown image with javascript: target drops src (inert) | flexmark_renderer::tests::inline_markdown_image_with_javascript_target_drops_src_inert | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | mailto: autolink stays a live link (allowlist permits mailto) | flexmark_renderer::tests::mailto_autolink_stays_a_live_link_allowlist_permits_mailto | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | undefined reference `[TODO]` is literal text, not a routed (broken) link | flexmark_renderer::tests::undefined_reference_todo_is_literal_text_not_a_routed_broken_link | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | allowed-url with an embedded quote is href-escaped, no attribute break-out | `html_writer::tests::allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out`; flexmark_renderer::tests::allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/SanitizationTest.kt | http(s) autolink <https://example.com> stays live | flexmark_renderer::tests::http_s_autolink_https_example_com_stays_live | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders checked, unchecked, nested, ordered, and loose task items with source text once | `html_writer::tests::renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once`; flexmark_renderer::tests::renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | not applicable | CommonMark rejects the unescaped < in this reference destination, whereas flexmark accepts it. The identical input is pinned as inert literal prose by flexmark_renderer::tests::reference_destinations_rejected_by_commonmark_remain_inert_literal_text and the JVM/Rust outputs are listed in render/departures.tsv. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [$group]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Complete renderer integration now exercises the original input and assertions, including the real domain slugger/resolver and unchanged HTML writer. |
| frameworks/markdown/RenderDeterminismTest.kt | determinism: $rel renders byte-identical (warm renderer vs a fresh one) | deferred | md-render-tests: the round plan assigns this whole-RenderedPage determinism test to that follow-up renderer test job |

Rust-only checks: 1,126 unique real-JVM page/fragment HTML inputs (1,086 exact matches; 40 listed parse differences, each pinning both outputs and a cause), absent-outcome fail-closed links/images, supplied absolute UTF-8 source ranges, 50,000 nested quotes on a 2 MiB thread stack, and 2,000/8,000-repeat document scaling. Each golden is generated by HtmlWriterOracle.java beside its input corpus. No new dependency, Kotlin code, or renderer pipeline was added.

Validation mutation: replaced the href attribute helper with raw URL emission. `html_writer::tests::allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out` failed on quote-href page bytes (raw quote instead of &quot;). Restored the helper by editing; the same test passed.

Compatibility details: valid entity spellings remain literal in attributes (including unknown named entities), while raw HTML double-escapes authored entities and parsed prose escapes the decoded text. A fenced code block's final bare CR run is removed as on the JVM, and code, HTML block and inline HTML text normalize each run of CRs, with an LF after it, to one LF, as the JVM's normalizeEOL does. That function writes the LF only when more text follows, so a CR run that ends an HTML block's text writes nothing; indented code still ends with its LF because flexmark appends one there. Adjacent callout wrappers and comment paragraphs retain flexmark's inter-element whitespace. Parser acceptance follows SourceTree's CommonMark/GFM dialect. `parse-differences.tsv` pins both renderings and causes for 40 parse differences: seven short table separators, padded or ragged table rows (four), an adjacent-pipe colspan cell, table interruption of a callout marker paragraph (two), task markers without whitespace (two) and a heading after a task marker, an overflowing numeric entity (two), spaces or a tab in an angle-delimited link destination (two), triple-tilde delimiter parsing, a textarea block across a blank line or before a final CR line (two), NUL in a link destination or autolink (two), pulldown-cmark rejecting inline links whose title has a backslash escape after a line break (six), a tab before a line break kept in flexmark's text (three), a space and a tab before a line break read as a hard break by pulldown-cmark (two), a quoted next line taken as a reference title by pulldown-cmark, an ordered list starting at 2 interrupting an item paragraph in flexmark, and the next line's indentation kept in flexmark's text after a backslash hard break before a CR. Twenty-five former rows were SourceTree span differences, tab-indented nested lists and blocks after a partly consumed tab after `>`. They match exactly since `block_range` follows flexmark's column model, with no writer change.

Line and title rules: flexmark's line writer drops the spaces that open an output line and keeps tabs in that run, and never writes a second blank line in a row, outside preformatted code; this one rule covers HTML block and comment continuation lines, entity-decoded LF in text and attributes, soft breaks and title continuations. A line holding a tab is not blank (`<pre>\n \t \ny` gives a `\t` line). HTML block text comes from the source bytes of each content line, keeping a tab that its container consumed only partly. Inline HTML is read from source like paragraph content, so a comment, processing instruction or CDATA across quote lines loses the `>` markers that pulldown-cmark keeps in its value, and its continuation indentation becomes spaces the line rule drops. An entity-decoded CR outside code stays a CR, except that the line writer reads a CRLF as a line ending: a line holding only the CR of a CRLF is blank, written as an LF and counted toward the blank-line limit. Inline titles take each continuation line's container prefixes off with a blockquote and list-item column model and keep the remaining indentation, tabs expanded, which survives only after a lone CR. The model locates a nested container by its marker, since pulldown can start a tab-indented nested list at the preceding line ending. Image alt text writes a soft break's own line ending. A hard break writes only its last character when the next line's paragraph text starts right after it, and the whole break, spaces or backslash included, when a container prefix or indentation comes between. A code span writes its bytes between its backtick runs, read the same way as titles. Reference titles keep their definition's source lines, container markers included. Both are recovered from existing source spans after the pulldown-cmark title agrees, and neither parses Markdown again. A numeric reference to a surrogate renders `?` in text and titles, as the JVM's UTF-8 encoder writes it. Inline image alt text omits undefined-reference brackets (an image reference keeps them as literal text) and brackets each numeric character reference, as flexmark's alt collection does. Inside an inline image that is itself in link text, `[![a [b]](i)](u)` now gives alt `a b` as on the JVM, since SourceTree's omitted-bracket set no longer skips references that an enclosing link holds. Known limit: inside emphasis in an image reference's text, flexmark omits undefined-reference brackets from the alt (`![a *[x]* b][r]` gives `a x b`), while the writer keeps an image reference's text literal (`a [x] b`). The collected text matches the JVM; the alt needs the same emphasis rule in the writer. The writer performs no I/O and has no Kotlin exception/catch boundary or thread-interruption arm to translate.


The corpus holds the original 66 cases, 177 validator probes, eight title and code-span boundary
inputs, 234 re-check probes, 93 boundary inputs for the line, title, alt, cell and entity rules,
365 second re-check probes and 183 third re-check probes: 1,126 unique inputs. Second re-check rows
that put `[x]` in a list item are left out, since flexmark reads it as a task marker, a listed class.
The committed HtmlWriterOracle.java regenerates every expectation against the supplied flexmark
0.64.8 classpath. Corpus membership, uniqueness, 1,086 exact matches, 40 listed rows and the one-MB
file limit are asserted. A listed row whose Rust tree has other links or headings than
the JVM's supplies them explicitly. Page projections slice frontmatter before parsing, while fragment
projections retain it, matching the Kotlin renderer's two entry points.

RED evidence before writer changes: the expanded JVM corpus failed on 44 of 243 inputs. Failures
included quote/callout comment continuation markers (`sr-comment-3` through `sr-comment-6`, nested
and blank-line quotes), HTML continuation indentation and first-line indentation (`html-pre`,
`html-indented`, `comment-indented`), loose-task closing whitespace (`task-ordered-loose`,
`loose-task-single`, `loose-task-comment-last`, `callout-in-loose-task`), empty loose-item and leading
callout whitespace (`loose-empty-item`, `tight-callout-then-text`), code-span whitespace
(`codespan-spaces`, `codespan-tab`), later tight-item paragraphs (`tight-two-paragraphs`), empty table
cells (`table3-empty-cells`), NUL escaping (`nul-text`, `nul-title`, `sr-body`) and a lone CR in an
inline title (`cr-title`). A later boundary input caught form-feed being collapsed incorrectly;
code spans now collapse only space, tab, CR and LF.

RED evidence before the line, title, cell and alt rules: the writer failed 157 of the 578 inputs
(`cargo test` stopped first at `A-quote-tab-marker`), the 30 listed rows among them. Failures
included tab-indented HTML block and comment continuation lines (`B1-pre-tab`, `ws-div-tab`,
`ws-list-div-tab-deep`, `ws7-div-mid`), blank-cell first characters (`E-tab-only`, `cell-ff`,
`cell-header-tab`), escaped pipes in table code (`table3-inline`, all five `p8-tcode-` rows), inline
HTML continuation indentation (`ih-sp`, `ih-tab`, `ih-quote`, `ih-comment-inline`), alt
undefined-reference brackets (`alt-undef-ref-lf`, `alt-collapsed-undef`, `alt-only-ref`), reference
titles (`cr-title-reference`, `G-ref-paren`, `ref-title-quote-lf`), inline titles in containers or
with kept indentation (`G-inline-quote-container`, `G-inline-indented-cont`, `title-ordered-cr`,
`title-quote-tab-cr`), entity line starts (`line-entity-lf`, `line-heading-entity-lf`), surrogates
(`p8-surrogate`) and numeric alt references (`alt-numeric-letter`). Both former reference-title departures now match, so `title-eol-differences.tsv`
is gone. Removing the newline check from CalloutNodeRenderer::close failed three writer and adapter
tests; consuming no list-item indentation on continuation lines failed `title-bullet-second-line-cr`.

RED evidence before the blank-line limit, CR-run normalization, alt break and code bytes, source-read
inline HTML and marker-located nested containers: the writer failed 102 of the 943 inputs (`cargo
test` stopped first at `L-lf3`), the 30 earlier listed rows among them. Failures included repeated
blank lines (`L-lf3`, `BL-comment-3`, `BL-pre`, `BL-title-ent`, `BL-hard-ent`,
`D-comment-list-blank`), alt breaks (`M-alt-cr`, `M-alt-crlf`, `CR-alt-quote`, `AB-hard-bs-cr`,
`AB-nested-image`), alt code (`M-alt-code-lines`, `M-alt-code-lead`, `M-alt-table-code`,
`AB-code-quote-lines`), inline HTML across quote lines (`IH-comment-quote`, `IHC-cdata`, `IHC-q-l`,
`IHC-callout`), CR runs (`E-fence-cr2`, `E-indented-cr2`, `E-comment-cr2`, `E-fence-cr-end`) and
the tab-indented nested item title (`CC2-list-sub-tab`, `D-tab-nested-item-text` fragments).

RED evidence before the hard-break adjacency rule, the trailing CR run in HTML block text and the
CRLF blank line: the writer failed 95 of the 1,126 inputs (`cargo test` stopped first at
`B1-cr-resets`), the 49 earlier listed rows among them. Failures included CRLF hard breaks in alt
(`B2-hard-bs-crlf`, `B2h-sp-crlf`), hard breaks behind a quote prefix, list indentation or leading
spaces (`B2-hard-bs-cr-quote`, `B2h-quote-sp-lf`, `B2h-list-bs-crlf`, `B2h-sp-cr-lead`), trailing CR
runs in HTML blocks (`B5t-pre-lf-cr`, `B5t-script-crlf-cr`, `B5t-cdata-lf-cr`,
`B5-comment-open-eof-lf-cr`) and CRLF blank lines (`B1-cr-resets`, `B1c-lf-cr-lf`, `B1c-title`,
`B1c-lf-cr-soft`).

## Renderer pipeline

Rust tests are in `flexmark_renderer.rs`. The following rows add tests not previously recorded above.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/markdown/HeadingsListTest.kt | deploy-guide.md headings: document order, levels, and PB-SLUG-1 ids | flexmark_renderer::tests::deploy_guide_md_headings_document_order_levels_and_pb_slug_1_ids | Same input and expected values through the complete renderer. |
| frameworks/markdown/HeadingsListTest.kt | PB-SLUG-1 text extraction keeps code-span / link / emphasis text and strips markup | flexmark_renderer::tests::pb_slug_1_text_extraction_keeps_code_span_link_emphasis_text_and_strips_markup | Same input and expected values through the complete renderer. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [setup]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r5]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r6]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r7]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r8]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r9]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r10]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r11]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r12]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r13]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r14]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r15]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r16]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r17]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [punct]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r19]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r20]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r21]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r22]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r23]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r24]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [r25]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [stranded]: rendered HTML ids reproduce the frozen goldens | flexmark_renderer::tests::heading_id_bridge_group_rendered_html_ids_reproduce_the_frozen_goldens | Shared test checks this allocator group in document order; 27 rows total. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 1: "../infra/kubernetes.md" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 2: "setup.md" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 3: "./setup.md#prerequisites" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 4: "/api/rest.md" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 5: "../infra/assets/diagram.svg" renders as asset | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 6: "#rollback" renders as anchor | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 7: "../notes/release%20notes%202026.md" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 8: "../notes/re%CC%81union.md" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 9: "does-not-exist.md" renders as broken_missing | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 10: "../../outside.txt" renders as outside_content_root | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 11: "../api/REST.md" renders as broken_case_mismatch | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 12: "setup" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 13: "../" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 14: "../api/" renders as broken_missing | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 15: "../api/rest.md#no-such-heading" renders as page | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 16: "https://example.com/a.md" renders as external | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 17: "mailto:ops@example.com" renders as external | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 18: "javascript:alert(1)" renders as blocked_scheme | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 19: "//cdn.example.com/lib.js" renders as external | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 20: "ftp://files.example.com/spec.md" renders as blocked_scheme | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 21: "tel:+15551234567" renders as blocked_scheme | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 22: "notes:stuff.md" renders as blocked_scheme | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 23: "./notes:stuff.md" renders as broken_missing | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 24: "" renders as broken_malformed | not applicable | Kotlin deliberately skips this row in its render bridge; domain resolver goldens cover it. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 25: "setup%2Fextra.md" renders as broken_malformed | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 26: "%252e%252e/secret.md" renders as broken_missing | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 27: "%2e%2e/%2e%2e/outside.txt" renders as outside_content_root | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 28: "setup.md%23prerequisites" renders as broken_missing | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 29: "caf%E9-notes.md" renders as broken_malformed | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 30: "../infra/assets/diagram.svg?v=2" renders as asset | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 31: "setup.md#100% done" renders as broken_malformed | not applicable | Kotlin deliberately skips this row in its render bridge; domain resolver goldens cover it. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 32: "#café" renders as anchor | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 33: "#caf%E9" renders as broken_malformed | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row 34: "Setup" renders as broken_case_mismatch | flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class | Same source path, Markdown node type, outcome, URL and HTML safety assertions. |

The adapter exports `FlexmarkRenderer::new(Arc<dyn PageIndexView>)`, implements `MarkdownRenderer::render`
and `render_fragment`, and has a redacted `Debug`. All helper state is per call. No dependency or other adapter was changed.
The body detector runs on bytes before decoding; frontmatter values are never parsed by the renderer. Strict body decoding
controls all block, heading and broken-link ranges. Replacement decoding uses the domain JVM-compatible helper, including
UTF-8 encodings of surrogate values. Byte ranges are absolute UTF-8, not UTF-16 positions. Range values that cannot fit the
port's i32 `SourceBlock` bounds are omitted rather than overflowing. This differs only for sources larger than 2 GiB.

The existing tree owns parser acceptance, lone-CR normalization and text whitespace. The writer owns raw-HTML escaping,
task accessibility, callout markup, source attributes and absent-resolution fail-closed behavior. Every link/image node that
has a target is resolved; undefined references remain prose. Authored destinations retain entities, backslashes and control
characters. The Kotlin and Rust LinkResolver scheme checks both receive tab, CR and LF unchanged, so no resolver change is
needed. Maps are keyed by arena identities; headings, links, blocks and sections follow tree pre-order, never map iteration.
Every heading, including one inside a container, starts a section through the existing collector; its allocated ID is shared
with HTML. No interruption or exception arm exists in the Kotlin pipeline: malformed UTF-8 is a null-returning local decode
failure, represented by `Option`, while the renderer port itself declares no recoverable failure.

New Rust-only tests pin strict/malformed UTF-8, frontmatter-invalid/body-valid bytes, absolute multibyte ranges, fragment
omissions, Kotlin whitespace, inert control-character destinations, and cache/direct equivalence on the original fixture corpus with exact tree
restoration. A separate nested-image test asserts the JVM cached text, which direct collection now also gives. Link text is collected bottom-up by temporarily collapsing completed child links, then restoring every original
kind and child vector. Each edge is collected once, plus the bytes the link outputs must own. A 30,000-nested-image workload
renders on a 2 MiB stack in under ten seconds in the debug test; its index uses constant-time misses so fixture-index scans
do not dominate the renderer measurement.

`tests/fixtures/render/RenderOracle.java` regenerates 39 parser/visitor cases and three JVM replacement-decoder cases using
cached flexmark 0.64.8 jars without Gradle or assertions. `departures.tsv` retains both oracle expectations and exact Rust
expectations for four rows: three approved parser-dialect differences (hostile reference destination, tab destination,
lone-CR destination) and one corrected flexmark numeric-entity text corruption. The former inherited source-tree row,
`[![a **b** ![c](i) [d]](i)](u)`, now gives the JVM's `d` in all PageLink texts and left the file.

Validation mutation: resolved every link using `wrong/root/page.md` rather than its supplied source path.
`flexmark_renderer::tests::link_bridge_row_row_no_link_renders_as_outcome_class` failed at golden row 1,
`broken_missing` versus `page`. Restored the original source-path argument by editing; the same focused test passed.
The wider property/determinism/selection/differential suite belongs to md-render-tests and is not claimed here.


### Renderer range coverage and inherited collector departures

`render/ranges-inputs.tsv` and `render/ranges-oracle.tsv` retain 20 inputs and their complete JVM page projections.
The supplied validator `PageOracle.java` generated them against the compiled classes in
`/Volumes/Dock/Dev/GitHub/luinstra/plainbase/server/build/install/plainbase/lib/`.
`render/CoreOracle.java` independently generates `core-oracle.tsv` using the exact
`SourceRangesTest.renderWithCore` options and callout renderer. The six escaped-HTML renderer rows
compare against that core output, rather than hand-authored HTML.

`flexmark_renderer::tests::inherited_source_tree_departures_are_pinned_to_their_owner` asserts every row of
`render/source-tree-departures.tsv`, including its JVM projection, current Rust value and `source-tree` owner.
These remaining collector/parser differences are not renderer parity:

| Class | Field and departure | Owner |
| --- | --- | --- |
| F | `table3-html` retains text between inline HTML (`x&` before the next row instead of JVM `&`); Rust is correct. | source-tree |
| G | `IHC-pi` and `IHC-decl` recognize processing instructions/declarations across quote lines differently; parser dialect. | source-tree |
| H | `H-hard-break` corrects sequence-builder gap fill: heading text `a\nb`, id `a-b`, beside JVM `a  \nb` and `a---b`. | source-tree |

The former classes now match the JVM projection and are pinned positively by
`corrected_source_tree_text_matches_the_jvm_page_projection`: multiline code across quote or list prefixes
(heading id `a-b`, text `a\nb`), an undefined reference inside image-reference text (`a [b] c`), undefined
image references (`x alt y`) and an empty table cell (`f g`). The quoted setext heading
`H-hard-break` is a corrected source-tree departure: flexmark's sequence builder fills the hard break's
spaces, yielding text `a  \nb` and id `a---b`; Rust collects `a\nb` with id `a-b`. Both fields are pinned
in `source-tree-departures.tsv`, which grows from three to five field rows. `TW-atx-heading-tab` was
a range fix rather than a parse difference: flexmark's tree holds
`Heading[0,3]` with `Text[2,3]`, so its text node already ends before the tab, while pulldown's text runs
over it. The source tree now ends ATX text nodes where the heading text ends, so the page HTML equals the
JVM's, pinned by `trailing_atx_heading_tab_stays_out_of_heading_html_and_text`. The setext
`TW-heading-tab` row in the HTML writer's `parse-differences.tsv` stays: there flexmark's text keeps the tab.

`link_source_ranges_obey_the_same_i32_limit_as_block_ranges` exercises `resolve` with a small tree at
synthetic absolute offsets: an end of i32::MAX is retained; i32::MAX + 1 and starts beyond the limit
omit block and link ranges and emit no link-source attribute. No multi-gigabyte allocation is needed.
Sanitization ports assert absence of `href=` across the entire HTML. Repeated-callout determinism uses
`callouts/tasks.md`; the native callout port uses the original single-page index.
`cached_nested_image_link_text_matches_the_jvm_and_restores_the_tree` pins `[![a [ ] b](i)](u)` to JVM
cached link text `a  b`, which direct collection now also returns; node kinds, child vectors and order are restored.

Mutation evidence: forcing ranges on malformed UTF-8 failed both newly ported native rows. Replacing
`absolute(tree.block_range(id), start)` with offset zero failed the ported
`source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes` row, showing `0-12` instead of `34-46`.
Each of the 11 collector fixture fields separately failed when required to equal its JVM value
(eight of them now match after the source-tree fix). Adding `href=` in an unrelated HTML attribute
failed the stricter sanitization assertion. Collecting cached links in preorder instead of bottom-up
failed the nested-image JVM text assertion. Before the link-limit repair, its new boundary test failed
on `2147483633..2147483648`. All temporary mutations were restored.
