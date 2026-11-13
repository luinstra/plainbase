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
| frameworks/markdown/SourceRangesTest.kt | source ranges map rendered blocks and headings to raw UTF-8 bytes | source_tree::tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes; callout_adapter::tests::source_ranges_map_rendered_blocks_and_headings_to_raw_utf_8_bytes | Same BOM/frontmatter/body input; byte bounds, duplicate headings and literal heading slices ported. Full block spans also compared against the Java oracle (`span-oracle.tsv` row `source-ranges`), which replaces the flexmark AST and representative-start comparisons. Full-page HTML and task rendering assertions remain deferred to md-render. Same complete source fixture now also checks NOTE recognition, unchanged wrapper range and Unicode body after removal in callout_adapter::tests; full-page HTML remains deferred. |
| frameworks/markdown/SourceRangesTest.kt | each mapped rendered block has one source attribute across the supported block corpus | source_tree::tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus; callout_adapter::tests::each_mapped_rendered_block_has_one_source_attribute_across_the_supported_block_corpus | Same source, seven items, two HTML blocks and list-paragraph exclusion ported. The block-kind coverage assertion is held by the exact `span-oracle.tsv` row `block-corpus`. Full-document source-attribute equality and the escaped `<div>` paragraph remain deferred to md-render (writer from md-html). Same complete corpus now also checks the TIP title and exactly one source attribute on its wrapper, none on its generated title, in callout_adapter::tests; full-document attribute equality remains deferred. |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML blocks preserve Flexmark core output and map container source spans | source_tree::tests::escaped_html_blocks_preserve_flexmark_core_output_and_map_container_source_spans; callout_adapter::tests::callout_html_blocks_and_comments_keep_the_same_nodes_and_slices | All six exact source/raw-block pairs ported. Escaped HTML/core-output comparison deferred to md-render (it renders through `FlexmarkRenderer.render`; escaped HTML blocks are written by md-html). The two callout inputs now also retain original HTML node identities and exact slices after marker removal in callout_adapter::tests; escaped emission remains deferred. |
| frameworks/markdown/SourceRangesTest.kt | escaped HTML comments carry source ranges across line endings and containers | source_tree::tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers; callout_adapter::tests::callout_html_blocks_and_comments_keep_the_same_nodes_and_slices | All six exact source/raw-comment pairs ported. Attribute and escaped-output assertions deferred to md-render (escaped comment output written by md-html). The two callout inputs now also retain original comment node identities and exact slices after marker removal in callout_adapter::tests; escaped emission remains deferred. |
| frameworks/markdown/SourceRangesTest.kt | literal source slices keep paragraph endings and distinguish fenced from indented code endings | literal_source_slices_keep_paragraph_endings_and_distinguish_fenced_from_indented_code_endings | Ported completely against span API with identical input and expected paragraph/code slices |
| frameworks/markdown/SourceRangesTest.kt | callout wrapper range retains its removed marker line | callout_wrapper_range_retains_its_removed_marker_line | Exact source wrapper span ported in source_tree; callout_adapter::tests::callout_wrapper_range_retains_its_removed_marker_line now checks marker removal and the wrapper source attribute against the same input. Full-page integration (the emitted attribute equals the page's blockquote block) deferred to md-render (FlexmarkRenderer) |
| frameworks/markdown/SourceRangesTest.kt | callout body paragraph range retains the removed NOTE marker line | callout_body_paragraph_range_retains_the_removed_note_marker_line | Exact source paragraph span ported in source_tree; callout_adapter::tests::callout_body_paragraph_range_retains_the_removed_note_marker_line now checks the same paragraph after marker removal |
| frameworks/markdown/SourceRangesTest.kt | leading-indented blockquote code starts no earlier than its blockquote | leading_indented_blockquote_code_starts_no_earlier_than_its_blockquote | Identical input; code slice contained in quote slice |
| frameworks/markdown/SourceRangesTest.kt | leading-indented list item code starts no earlier than its list item | leading_indented_list_item_code_starts_no_earlier_than_its_list_item | Identical input; both code boundaries contained in item slice |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering keeps leading thematic breaks and setext headings as body Markdown | deferred | md-render: requires FlexmarkRenderer.render_fragment and the HTML writer (md-html); neither is implemented in this unit |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering escapes HTML and keeps link rewriting | deferred | md-render: requires the fragment HTML writer and LinkResolver integration in FlexmarkRenderer |
| frameworks/markdown/SourceRangesNativeTest.kt | brokenLinkOccurrenceUsesStrictUtf8ByteBoundaries | broken_link_occurrence_uses_strict_utf8_byte_boundaries | Identical valid-byte input and exact absolute occurrence slice ported. The invalid-byte page, which suppresses attributes only in the renderer, is deferred to md-render |
| frameworks/markdown/SourceRangesNativeTest.kt | malformedUtf8DisablesRangesWhileReplacementRenderingRemainsAvailable | deferred | md-render: SourceTree accepts a decoded str. Strict decode, replacement decode and suppression of all page ranges belong to FlexmarkRenderer |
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
The exclusion classes total 114 corrected defects, 132 dialect differences and 14 pulldown departures.
The four `test:callout-ordinary` line-ending variants are corrected defects under ruling (b),
matching callout's `lowercase` and `unknown` cases: flexmark appends a stray closing bracket,
rather than recognizing different Markdown syntax. The separate top-level `[!NOTE ]` case in
`reference-text-departures.tsv` is a ruling-(a) dialect difference: Rust collects `!NOTE ` while
flexmark collects `!NOTE`. Both exact values and the input are pinned by
`callout_adapter::tests::source_tree_reference_text_departures_keep_flexmark_values_beside_rust_values`.
It needs a collected-text fixture because section end-trimming hides that trailing space.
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

## Callout adapter

`CalloutAdapter.kt` is implemented in `callout_adapter.rs`. Its public API is `CalloutType`
(`wire_value`, `title`), `CalloutMetadata::{of,type_of}`, `CalloutAdapter::apply`, and
`CalloutNodeRenderer::{new,render}`. Metadata owns an insertion-ordered map keyed by stable arena
node IDs. The parser-library renderer factory and handler registration become a direct renderer
constructor; `render` returns false for ordinary quotes so the HTML writer delegates to its core
blockquote path. It invokes the supplied child writer once for recognized quotes, uses only fixed
type/title strings and numeric source bounds, and leaves the generated title unattributed.
The wrapper closes with `</div>` without a newline. `supported-wrappers.html` is the JVM renderer's
output projected onto wrappers/titles, excluding body paragraphs and the final document newline;
`fragment.html` likewise pins the adapter output before document finalization. md-html must preserve
the inter-element whitespace: consecutive callouts meet at `</div><div class="pb-callout" ...`,
and a following paragraph meets at `</div><p ...`. A document-final newline is a separate writer concern.

The two dedicated callout rows in the Source tree table are completed against the same input
fixtures in `callout_adapter::tests`. The broader SourceRangesTest rows above also have adapter-only projections;
their full HTML assertions remain deferred to md-render (FlexmarkRenderer, writer from md-html).

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders every supported callout with a fixed accessible title | deferred | Deferred to md-html (HTML writer; the input needs no link resolution), full-page integration in md-render (FlexmarkRenderer). Adapter-only projection with identical input: callout_titles_are_fixed_accessible_and_have_no_source_attribute, including the exact Kotlin section text and all five wrapper/title combinations |
| frameworks/markdown/CalloutsTaskListsTest.kt | recognizes marker-only, CRLF, and lazy-continuation callouts | deferred | Deferred to md-html (HTML writer; the inputs need no link resolution), full-page integration in md-render (FlexmarkRenderer); identical marker-only and lazy inputs are frozen in the adapter oracle, including empty text and CRLF removal |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps ordinary, unknown, later, escaped, entity, code, and defined-reference markers ordinary | deferred | Deferred to md-render (FlexmarkRenderer): requires full-page HTML and rewritten links. Each recognition class is covered independently by the JVM adapter oracle; its text defects are explicitly listed |
| frameworks/markdown/CalloutsTaskListsTest.kt | preserves headings, links, nested callouts, and blocked-link behavior in one AST | deferred | Deferred to md-render: heading IDs and blocked-link outcomes require FlexmarkRenderer with LinkResolver. Rust-only empty_marker_paragraph_is_unlinked_without_renumbering_body_nodes checks preserved headings, links, ranges, sections and nested callouts in the same arena |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps duplicate heading ids, body text, references, and hostile HTML exact across callout containers | deferred | Deferred to md-render: requires heading allocation, link resolution and escaped HTML emission in FlexmarkRenderer |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders the same callout deterministically on repeated renders | deferred | Deferred to md-render: full RenderedPage equality requires FlexmarkRenderer |
| nativeTest/frameworks/markdown/CalloutsTaskListsNativeTest.kt | native renderer handles callout task list and blocked link | deferred | Deferred to md-render (native twin of CalloutsTaskListsTest): requires the complete renderer and blocked-link/task HTML paths; there is no JVM/native-image split for the Rust adapter |

The task-list-only test does not exercise callouts and is deferred to md-html (the HTML writer). No assigned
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
inside unresolved reference labels, omission of hard-break syntax spaces, and a quote-prefixed
continuation title consumed by pulldown as part of a definition but kept as paragraph text by flexmark
(whose text also has the stray closing bracket). Recognition agrees in all four; the source-tree
parser and collector were not changed by this adapter.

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
corrected text rows, four inherited text departures and one top-level collected-text departure.
