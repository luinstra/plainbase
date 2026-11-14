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
| frameworks/markdown/SourceRangesTest.kt | escaped HTML comments carry source ranges across line endings and containers | source_tree::tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers; callout_adapter::tests::callout_html_blocks_and_comments_keep_the_same_nodes_and_slices; html_writer::tests::escaped_html_comments_carry_source_ranges_across_line_endings_and_containers | All six exact source/raw-comment pairs and full JVM page/fragment HTML assertions ported. The HTML writer checks source attributes and escaped continuation container markers for LF/CRLF quotes and callouts against HtmlWriterOracle.java. Adapter tests retain original comment node identities and slices after marker removal. |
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
their full HTML assertions remain deferred to md-render (FlexmarkRenderer, writer from md-html).

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders every supported callout with a fixed accessible title | `html_writer::tests::renders_every_supported_callout_with_a_fixed_accessible_title` | Same Markdown, all HTML assertions and exact section text; page and fragment bytes also match the real JVM renderer |
| frameworks/markdown/CalloutsTaskListsTest.kt | recognizes marker-only, CRLF, and lazy-continuation callouts | `html_writer::tests::recognizes_marker_only_crlf_and_lazy_continuation_callouts` | Same two inputs, HTML assertions, empty/nonempty sections and exact body text; exact JVM HTML bytes |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps ordinary, unknown, later, escaped, entity, code, and defined-reference markers ordinary | deferred | Deferred to md-render (FlexmarkRenderer): requires full-page HTML and rewritten links. Each recognition class is covered independently by the JVM adapter oracle; its text defects are explicitly listed |
| frameworks/markdown/CalloutsTaskListsTest.kt | preserves headings, links, nested callouts, and blocked-link behavior in one AST | deferred | Deferred to md-render: heading IDs and blocked-link outcomes require FlexmarkRenderer with LinkResolver. Rust-only empty_marker_paragraph_is_unlinked_without_renumbering_body_nodes checks preserved headings, links, ranges, sections and nested callouts in the same arena |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps duplicate heading ids, body text, references, and hostile HTML exact across callout containers | deferred | Deferred to md-render: requires heading allocation, link resolution and escaped HTML emission in FlexmarkRenderer |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders the same callout deterministically on repeated renders | `html_writer::tests::renders_the_same_callout_deterministically_on_repeated_renders` | Same input, repeated fresh tree/metadata/writer output and section text; full RenderedPage pipeline equality remains with md-render |
| nativeTest/frameworks/markdown/CalloutsTaskListsNativeTest.kt | native renderer handles callout task list and blocked link | deferred | Deferred to md-render (native twin of CalloutsTaskListsTest): requires the complete renderer and blocked-link/task HTML paths; there is no JVM/native-image split for the Rust adapter |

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

## HTML writer

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/markdown/SanitizationTest.kt | raw <script> in Markdown is escaped to visible text, not live markup | `html_writer::tests::raw_script_in_markdown_is_escaped_to_visible_text_not_live_markup` | Same input and assertions; full JVM page/fragment HTML bytes |
| frameworks/markdown/SanitizationTest.kt | raw <img onerror=…> in Markdown is escaped to visible text | `html_writer::tests::raw_img_onerror_in_markdown_is_escaped_to_visible_text` | Same input and assertions; full JVM page/fragment HTML bytes |
| frameworks/markdown/SanitizationTest.kt | javascript: link renders inert (blocked_scheme, no href) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | data: link renders inert (blocked_scheme, no href) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | ftp: link renders inert : allowlist, not blocklist (a non-dangerous scheme is still blocked) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | core autolink <javascript:…> is routed through the allowlist and rendered inert | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | reference-style javascript: link renders inert (no live href) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | reference-style data: link renders inert (no live href) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | reference-style image with javascript: target renders inert (no live src) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | inline Markdown image with javascript: target drops src (inert) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | mailto: autolink stays a live link (allowlist permits mailto) | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | undefined reference `[TODO]` is literal text, not a routed (broken) link | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/SanitizationTest.kt | allowed-url with an embedded quote is href-escaped, no attribute break-out | `html_writer::tests::allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out` | Same input and assertions, with supplied resolution for the allowed URL; full JVM page/fragment HTML bytes |
| frameworks/markdown/SanitizationTest.kt | http(s) autolink <https://example.com> stays live | deferred | md-render owns real LinkResolver/pipeline assertions; writer projection with frozen JVM outcomes and exact page/fragment HTML is covered by html_bytes_match_real_jvm_page_and_fragment_rendering |
| frameworks/markdown/CalloutsTaskListsTest.kt | renders checked, unchecked, nested, ordered, and loose task items with source text once | `html_writer::tests::renders_checked_unchecked_nested_ordered_and_loose_task_items_with_source_text_once` | Same Markdown, all HTML assertions and exact section text; exact JVM bytes include the loose task paragraph wrapper |
| frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | deferred | md-render: the broken_missing outcome comes from LinkResolver through FlexmarkRenderer, neither ported in this crate. Its `data-pb-link-target` escaping assertion is about this writer's output; the writer escapes the same characters in the quote-href and escaped-attributes JVM byte cases |
| frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [$group]: rendered HTML ids reproduce the frozen goldens | deferred | md-render: the ids come from the domain slugger through FlexmarkRenderer. The writer emits supplied ids as `id` attributes (JVM byte cases plain, mixed-callouts, duplicate-headings) |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass | deferred | md-render: the outcomes and URLs come from LinkResolver through FlexmarkRenderer |
| frameworks/markdown/RenderDeterminismTest.kt | determinism: $rel renders byte-identical (warm renderer vs a fresh one) | deferred | md-render-tests: whole-RenderedPage equality needs FlexmarkRenderer |

Rust-only checks: 1,126 unique real-JVM page/fragment HTML inputs (1,061 exact matches; 65 listed rows, of which 40 are parse differences and 25 are SourceTree span differences, each pinning both outputs and a cause), absent-outcome fail-closed links/images, supplied absolute UTF-8 source ranges, 50,000 nested quotes on a 2 MiB thread stack, and 2,000/8,000-repeat document scaling. Each golden is generated by HtmlWriterOracle.java beside its input corpus. No new dependency, Kotlin code, or renderer pipeline was added.

Validation mutation: replaced the href attribute helper with raw URL emission. `html_writer::tests::allowed_url_with_an_embedded_quote_is_href_escaped_no_attribute_break_out` failed on quote-href page bytes (raw quote instead of &quot;). Restored the helper by editing; the same test passed.

Compatibility details: valid entity spellings remain literal in attributes (including unknown named entities), while raw HTML double-escapes authored entities and parsed prose escapes the decoded text. A fenced code block's final bare CR run is removed as on the JVM, and code, HTML block and inline HTML text normalize each run of CRs, with an LF after it, to one LF, as the JVM's normalizeEOL does. That function writes the LF only when more text follows, so a CR run that ends an HTML block's text writes nothing; indented code still ends with its LF because flexmark appends one there. Adjacent callout wrappers and comment paragraphs retain flexmark's inter-element whitespace. Parser acceptance follows SourceTree's CommonMark/GFM dialect. `parse-differences.tsv` pins both renderings and causes for 40 parse differences: seven short table separators, padded or ragged table rows (four), an adjacent-pipe colspan cell, table interruption of a callout marker paragraph (two), task markers without whitespace (two) and a heading after a task marker, an overflowing numeric entity (two), spaces or a tab in an angle-delimited link destination (two), triple-tilde delimiter parsing, a textarea block across a blank line or before a final CR line (two), NUL in a link destination or autolink (two), pulldown-cmark rejecting inline links whose title has a backslash escape after a line break (six), a tab before a line break kept in flexmark's text (three), a space and a tab before a line break read as a hard break by pulldown-cmark (two), a quoted next line taken as a reference title by pulldown-cmark, an ordered list starting at 2 interrupting an item paragraph in flexmark, and the next line's indentation kept in flexmark's text after a backslash hard break before a CR. Twenty-five further rows are SourceTree span differences, not parse or writer differences: after a `>` followed by a partly consumed tab, flexmark starts the HTML block (two rows) or the list (three rows) at the tab or marker, while `block_range` starts later (HTML) or at the quote marker (list); and pulldown starts a tab-indented nested list at the line ending before its tab (20 rows). The writer emits the caller-supplied range, so only the page `data-pb-src` differs.

Line and title rules: flexmark's line writer drops the spaces that open an output line and keeps tabs in that run, and never writes a second blank line in a row, outside preformatted code; this one rule covers HTML block and comment continuation lines, entity-decoded LF in text and attributes, soft breaks and title continuations. A line holding a tab is not blank (`<pre>\n \t \ny` gives a `\t` line). HTML block text comes from the source bytes of each content line, keeping a tab that its container consumed only partly. Inline HTML is read from source like paragraph content, so a comment, processing instruction or CDATA across quote lines loses the `>` markers that pulldown-cmark keeps in its value, and its continuation indentation becomes spaces the line rule drops. An entity-decoded CR outside code stays a CR, except that the line writer reads a CRLF as a line ending: a line holding only the CR of a CRLF is blank, written as an LF and counted toward the blank-line limit. Inline titles take each continuation line's container prefixes off with a blockquote and list-item column model and keep the remaining indentation, tabs expanded, which survives only after a lone CR. The model locates a nested container by its marker, since pulldown can start a tab-indented nested list at the preceding line ending. Image alt text writes a soft break's own line ending. A hard break writes only its last character when the next line's paragraph text starts right after it, and the whole break, spaces or backslash included, when a container prefix or indentation comes between. A code span writes its bytes between its backtick runs, read the same way as titles. Reference titles keep their definition's source lines, container markers included. Both are recovered from existing source spans after the pulldown-cmark title agrees, and neither parses Markdown again. A numeric reference to a surrogate renders `?` in text and titles, as the JVM's UTF-8 encoder writes it. Inline image alt text omits undefined-reference brackets (an image reference keeps them as literal text) and brackets each numeric character reference, as flexmark's alt collection does. Known limit: inside an inline image that is itself in link text, `[![a [b]](i)](u)` gives JVM alt `a b` but Rust `a [b]`, because SourceTree's omitted-bracket set skips every undefined reference overlapping a link range, the enclosing link included; the fix belongs in that set's construction. The writer performs no I/O and has no Kotlin exception/catch boundary or thread-interruption arm to translate.


The corpus holds the original 66 cases, 177 validator probes, eight title and code-span boundary
inputs, 234 re-check probes, 93 boundary inputs for the line, title, alt, cell and entity rules,
365 second re-check probes and 183 third re-check probes: 1,126 unique inputs. Second re-check rows
that put `[x]` in a list item are left out, since flexmark reads it as a task marker, a listed class.
The committed HtmlWriterOracle.java regenerates every expectation against the supplied flexmark
0.64.8 classpath. Corpus membership, uniqueness, 1,061 exact matches, 65 listed rows and the one-MB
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
