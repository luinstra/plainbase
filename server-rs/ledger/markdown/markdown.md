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
