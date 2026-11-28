# Test ledger: `domain/theming`

Kotlin paths below are relative to `server/src/test/kotlin/com/plainbase/` unless they start with `nativeTest/`, which
is `server/src/nativeTest/kotlin/com/plainbase/`. Rust tests are in `server-rs/crates/plainbase-domain/src/theming/`,
in the `tests` module of the named file.

Kotest builds these tests in loops. A Kotlin name with a `$variable` is one call that expands over data: it is one
row, its count is in parentheses, and one Rust test named after the template runs every expansion, with assertion
messages naming the case. Six loops in `TintedSchemeTest.kt` name each test by its label alone (`accepts $label` or
`rejects $label`, three call sites each), so those cases are one row and one Rust test each, under the case's own
Kotlin name.

## ThemeLeafTest.kt and LocalThemeStylesheetsTest.kt

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/theming/ThemeLeafTest.kt | accepts $label (11) | theme_selection.rs `accepts_label` | |
| domain/theming/ThemeLeafTest.kt | rejects $label (30) | theme_selection.rs `rejects_label` | |
| domain/theming/ThemeLeafTest.kt | rejects override alias $raw (8) | theme_selection.rs `rejects_override_alias_raw` | |
| domain/theming/ThemeLeafTest.kt | recognizes override alias $raw (8) | theme_selection.rs `recognizes_override_alias_raw` | |
| domain/theming/ThemeLeafTest.kt | does not recognize $raw as an override alias (4) | theme_selection.rs `does_not_recognize_raw_as_an_override_alias` | |
| domain/theming/ThemeLeafTest.kt | format follows the suffix of $raw (6) | theme_selection.rs `format_follows_the_suffix_of_raw` | |
| domain/theming/ThemeLeafTest.kt | selection resolves each mode and bundled selections have no leaf | theme_selection.rs `selection_resolves_each_mode_and_bundled_selections_have_no_leaf` | |
| domain/theming/ThemeLeafTest.kt | builtins resolve the complete definition for each mode | theme_selection.rs `builtins_resolve_the_complete_definition_for_each_mode` | Same-instance check becomes same-buffer (`std::ptr::eq`). |
| frameworks/filesystem/LocalThemeStylesheetsTest.kt | the bundled-only port serves both complete definitions and an empty override | theme_stylesheets.rs `the_bundled_only_port_serves_both_complete_definitions_and_an_empty_override` | Touches only `BundledThemeStylesheets` and `ThemeBuiltins`. |

## TintedSchemeTest.kt

All rows are `domain/theming/TintedSchemeTest.kt`; all Rust tests are in tinted_scheme.rs.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| TintedSchemeTest.kt | conversion is total for a near-cap $form $position with $label text (40) | `conversion_is_total_for_a_near_cap_form_position_with_label_text` | Kotlin's `encodeToByteArray().size` is `str::len`. |
| TintedSchemeTest.kt | accepts a long hyphen-separated slug | `accepts_a_long_hyphen_separated_slug` | |
| TintedSchemeTest.kt | rejects a long slug ending in an underscore | `rejects_a_long_slug_ending_in_an_underscore` | |
| TintedSchemeTest.kt | accepts a complete scheme | `accepts_a_complete_scheme` | |
| TintedSchemeTest.kt | accepts CRLF endings | `accepts_crlf_endings` | |
| TintedSchemeTest.kt | accepts mixed LF and CRLF endings | `accepts_mixed_lf_and_crlf_endings` | |
| TintedSchemeTest.kt | accepts no final line ending | `accepts_no_final_line_ending` | |
| TintedSchemeTest.kt | rejects control U+$code in a comment (63) | `rejects_control_u_code_in_a_comment` | |
| TintedSchemeTest.kt | rejects control U+$code in a quoted value (63) | `rejects_control_u_code_in_a_quoted_value` | |
| TintedSchemeTest.kt | rejects line separator U+$code in a comment (3) | `rejects_line_separator_u_code_in_a_comment` | |
| TintedSchemeTest.kt | rejects line separator U+$code in a value (3) | `rejects_line_separator_u_code_in_a_value` | |
| TintedSchemeTest.kt | rejects an unpaired $label surrogate (2) | not applicable | A Rust `str` cannot hold a lone surrogate. The theme adapter decodes files as strict UTF-8, which rejects encoded surrogates before conversion. |
| TintedSchemeTest.kt | accepts ASCII bounds | `accepts_ascii_bounds` | |
| TintedSchemeTest.kt | accepts non-ASCII bounds | `accepts_non_ascii_bounds` | |
| TintedSchemeTest.kt | accepts astral bounds | `accepts_astral_bounds` | U+10000 and U+10FFFF, the Kotlin surrogate pairs. |
| TintedSchemeTest.kt | accepts an embedded BOM | `accepts_an_embedded_bom` | |
| TintedSchemeTest.kt | accepts a quoted TAB | `accepts_a_quoted_tab` | |
| TintedSchemeTest.kt | accepts BOM and non-breaking space inside a plain value | `accepts_bom_and_non_breaking_space_inside_a_plain_value` | |
| TintedSchemeTest.kt | rejects a lone carriage return | `rejects_a_lone_carriage_return` | |
| TintedSchemeTest.kt | rejects a carriage return at EOF | `rejects_a_carriage_return_at_eof` | |
| TintedSchemeTest.kt | rejects a carriage return inside a quoted value | `rejects_a_carriage_return_inside_a_quoted_value` | |
| TintedSchemeTest.kt | rejects a CRLF inside a quoted value | `rejects_a_crlf_inside_a_quoted_value` | |
| TintedSchemeTest.kt | rejects a later control before an earlier key defect | `rejects_a_later_control_before_an_earlier_key_defect` | |
| TintedSchemeTest.kt | rejects a later line separator before an earlier value defect | `rejects_a_later_line_separator_before_an_earlier_value_defect` | |
| TintedSchemeTest.kt | rejects a value on line three with $label and final EOL $finalEol (4) | `rejects_a_value_on_line_three_with_label_and_final_eol_final_eol` | |
| TintedSchemeTest.kt | rejects a control on line three with $label and final EOL $finalEol (4) | `rejects_a_control_on_line_three_with_label_and_final_eol_final_eol` | |
| TintedSchemeTest.kt | accepts a document start on the first line | `accepts_a_document_start_on_the_first_line` | |
| TintedSchemeTest.kt | rejects a document end | `rejects_a_document_end` | |
| TintedSchemeTest.kt | rejects a first-line marker comment | `rejects_a_first_line_marker_comment` | |
| TintedSchemeTest.kt | rejects a marker suffix | `rejects_a_marker_suffix` | |
| TintedSchemeTest.kt | rejects a document end suffix | `rejects_a_document_end_suffix` | |
| TintedSchemeTest.kt | rejects a later document start | `rejects_a_later_document_start` | |
| TintedSchemeTest.kt | rejects a second document | `rejects_a_second_document` | |
| TintedSchemeTest.kt | accepts column-zero comments and empty or SP-only lines | `accepts_column_zero_comments_and_empty_or_sp_only_lines` | |
| TintedSchemeTest.kt | accepts comments and blank lines inside a palette | `accepts_comments_and_blank_lines_inside_a_palette` | |
| TintedSchemeTest.kt | rejects TAB indentation shape $index (4) | `rejects_tab_indentation_shape_index` | |
| TintedSchemeTest.kt | rejects a quoted key | `rejects_a_quoted_key` | |
| TintedSchemeTest.kt | rejects a single-quoted key | `rejects_a_single_quoted_key` | |
| TintedSchemeTest.kt | rejects SP before the colon | `rejects_sp_before_the_colon` | |
| TintedSchemeTest.kt | rejects TAB before the colon | `rejects_tab_before_the_colon` | |
| TintedSchemeTest.kt | rejects a TAB immediately after a top-level colon | `rejects_a_tab_immediately_after_a_top_level_colon` | |
| TintedSchemeTest.kt | rejects a TAB immediately after the palette colon | `rejects_a_tab_immediately_after_the_palette_colon` | |
| TintedSchemeTest.kt | rejects no SP after the colon | `rejects_no_sp_after_the_colon` | |
| TintedSchemeTest.kt | rejects a sequence | `rejects_a_sequence` | |
| TintedSchemeTest.kt | rejects an explicit key | `rejects_an_explicit_key` | |
| TintedSchemeTest.kt | rejects a YAML directive | `rejects_a_yaml_directive` | |
| TintedSchemeTest.kt | rejects a root scalar | `rejects_a_root_scalar` | |
| TintedSchemeTest.kt | rejects a digit-first key | `rejects_a_digit_first_key` | |
| TintedSchemeTest.kt | rejects a hyphen-first key | `rejects_a_hyphen_first_key` | |
| TintedSchemeTest.kt | rejects an underscore-first key | `rejects_an_underscore_first_key` | |
| TintedSchemeTest.kt | rejects a non-ASCII key | `rejects_a_non_ascii_key` | |
| TintedSchemeTest.kt | rejects a key with punctuation | `rejects_a_key_with_punctuation` | |
| TintedSchemeTest.kt | rejects a BOM before a key | `rejects_a_bom_before_a_key` | |
| TintedSchemeTest.kt | rejects a BOM before a comment | `rejects_a_bom_before_a_comment` | |
| TintedSchemeTest.kt | rejects two leading BOMs | `rejects_two_leading_boms` | |
| TintedSchemeTest.kt | rejects a 1025-character key | `rejects_a_1025_character_key` | |
| TintedSchemeTest.kt | accepts a 1024-character key | `accepts_a_1024_character_key` | |
| TintedSchemeTest.kt | accepts case-distinct top-level keys | `accepts_case_distinct_top_level_keys` | |
| TintedSchemeTest.kt | accepts ASCII key separators | `accepts_ascii_key_separators` | |
| TintedSchemeTest.kt | rejects reserved key $spelling (24) | `rejects_reserved_key_spelling` | |
| TintedSchemeTest.kt | rejects reserved plain value $spelling (24) | `rejects_reserved_plain_value_spelling` | |
| TintedSchemeTest.kt | rejects a repeated known key before its malformed value | `rejects_a_repeated_known_key_before_its_malformed_value` | |
| TintedSchemeTest.kt | rejects a repeated unknown key | `rejects_a_repeated_unknown_key` | |
| TintedSchemeTest.kt | rejects a repeated palette header | `rejects_a_repeated_palette_header` | |
| TintedSchemeTest.kt | rejects single quotes | `rejects_single_quotes` | |
| TintedSchemeTest.kt | rejects an escape | `rejects_an_escape` | |
| TintedSchemeTest.kt | rejects an unterminated quote | `rejects_an_unterminated_quote` | |
| TintedSchemeTest.kt | rejects text after a quote | `rejects_text_after_a_quote` | |
| TintedSchemeTest.kt | rejects an adjacent quoted comment | `rejects_an_adjacent_quoted_comment` | |
| TintedSchemeTest.kt | rejects a flow sequence | `rejects_a_flow_sequence` | |
| TintedSchemeTest.kt | rejects a flow mapping | `rejects_a_flow_mapping` | |
| TintedSchemeTest.kt | rejects an anchor | `rejects_an_anchor` | |
| TintedSchemeTest.kt | rejects an alias | `rejects_an_alias` | |
| TintedSchemeTest.kt | rejects a tag | `rejects_a_tag` | |
| TintedSchemeTest.kt | rejects a folded block | `rejects_a_folded_block` | |
| TintedSchemeTest.kt | rejects a literal strip indicator | `rejects_a_literal_strip_indicator` | |
| TintedSchemeTest.kt | rejects a literal keep indicator | `rejects_a_literal_keep_indicator` | |
| TintedSchemeTest.kt | rejects a literal trailing comment | `rejects_a_literal_trailing_comment` | |
| TintedSchemeTest.kt | rejects a literal trailing SP | `rejects_a_literal_trailing_sp` | |
| TintedSchemeTest.kt | rejects an internal hash in PLAIN | `rejects_an_internal_hash_in_plain` | |
| TintedSchemeTest.kt | rejects an internal TAB in PLAIN | `rejects_an_internal_tab_in_plain` | |
| TintedSchemeTest.kt | rejects a colon followed by SP in PLAIN | `rejects_a_colon_followed_by_sp_in_plain` | |
| TintedSchemeTest.kt | rejects a terminal colon in PLAIN | `rejects_a_terminal_colon_in_plain` | |
| TintedSchemeTest.kt | rejects a non-ASCII initial PLAIN letter | `rejects_a_non_ascii_initial_plain_letter` | |
| TintedSchemeTest.kt | rejects a numeric PLAIN value | `rejects_a_numeric_plain_value` | |
| TintedSchemeTest.kt | rejects a non-breaking-space before a comment | `rejects_a_non_breaking_space_before_a_comment` | |
| TintedSchemeTest.kt | rejects an empty top-level value shape $index (5) | `rejects_an_empty_top_level_value_shape_index` | |
| TintedSchemeTest.kt | rejects a top-level colon followed immediately by EOL | `rejects_a_top_level_colon_followed_immediately_by_eol` | |
| TintedSchemeTest.kt | rejects a literal block for $key (3) | `rejects_a_literal_block_for_key` | |
| TintedSchemeTest.kt | accepts a quoted SP trailer | `accepts_a_quoted_sp_trailer` | |
| TintedSchemeTest.kt | accepts a quoted TAB trailer | `accepts_a_quoted_tab_trailer` | |
| TintedSchemeTest.kt | accepts a quoted comment | `accepts_a_quoted_comment` | |
| TintedSchemeTest.kt | accepts an empty quoted value | `accepts_an_empty_quoted_value` | |
| TintedSchemeTest.kt | accepts a PLAIN value | `accepts_a_plain_value` | |
| TintedSchemeTest.kt | accepts a PLAIN comment | `accepts_a_plain_comment` | |
| TintedSchemeTest.kt | accepts a PLAIN TAB trailer | `accepts_a_plain_tab_trailer` | |
| TintedSchemeTest.kt | accepts a PLAIN SP TAB trailer | `accepts_a_plain_sp_tab_trailer` | |
| TintedSchemeTest.kt | accepts a PLAIN TAB comment trailer | `accepts_a_plain_tab_comment_trailer` | |
| TintedSchemeTest.kt | accepts an embedded PLAIN quote | `accepts_an_embedded_plain_quote` | |
| TintedSchemeTest.kt | accepts a PLAIN colon without following SP | `accepts_a_plain_colon_without_following_sp` | |
| TintedSchemeTest.kt | accepts a trimmed system TAB trailer | `accepts_a_trimmed_system_tab_trailer` | |
| TintedSchemeTest.kt | accepts a trimmed system SP TAB trailer | `accepts_a_trimmed_system_sp_tab_trailer` | |
| TintedSchemeTest.kt | accepts multiple SP after a top-level colon | `accepts_multiple_sp_after_a_top_level_colon` | |
| TintedSchemeTest.kt | accepts palette header trailer shape $index (5) | `accepts_palette_header_trailer_shape_index` | |
| TintedSchemeTest.kt | rejects a palette flow mapping | `rejects_a_palette_flow_mapping` | |
| TintedSchemeTest.kt | rejects a $label palette value (10) | `rejects_a_label_palette_value` | |
| TintedSchemeTest.kt | rejects a palette entry colon followed immediately by EOL | `rejects_a_palette_entry_colon_followed_immediately_by_eol` | |
| TintedSchemeTest.kt | rejects $label in a palette prefix (6) | `rejects_label_in_a_palette_prefix` | |
| TintedSchemeTest.kt | accepts several SP after a palette entry colon | `accepts_several_sp_after_a_palette_entry_colon` | |
| TintedSchemeTest.kt | accepts a palette value trailer | `accepts_a_palette_value_trailer` | |
| TintedSchemeTest.kt | rejects a repeated palette key before its malformed value | `rejects_a_repeated_palette_key_before_its_malformed_value` | |
| TintedSchemeTest.kt | accepts a literal description | `accepts_a_literal_description` | |
| TintedSchemeTest.kt | accepts a literal unknown key | `accepts_a_literal_unknown_key` | |
| TintedSchemeTest.kt | accepts an indented hash as literal content | `accepts_an_indented_hash_as_literal_content` | |
| TintedSchemeTest.kt | accepts TAB inside literal content | `accepts_tab_inside_literal_content` | |
| TintedSchemeTest.kt | accepts a less-indented trailing comment | `accepts_a_less_indented_trailing_comment` | |
| TintedSchemeTest.kt | accepts literal content ending at EOF | `accepts_literal_content_ending_at_eof` | |
| TintedSchemeTest.kt | rejects a literal block with $label (7) | `rejects_a_literal_block_with_label` | |
| TintedSchemeTest.kt | rejects literal content after a blank line | `rejects_literal_content_after_a_blank_line` | |
| TintedSchemeTest.kt | rejects literal content after a less-indented comment | `rejects_literal_content_after_a_less_indented_comment` | |
| TintedSchemeTest.kt | rejects less-indented literal text | `rejects_less_indented_literal_text` | |
| TintedSchemeTest.kt | rejects an unrelated indented line | `rejects_an_unrelated_indented_line` | |
| TintedSchemeTest.kt | rejects an indented PLAIN continuation | `rejects_an_indented_plain_continuation` | |
| TintedSchemeTest.kt | rejects entries under an empty unknown key | `rejects_entries_under_an_empty_unknown_key` | |
| TintedSchemeTest.kt | renders $system in the selected $mode scope without a declared variant (4) | `renders_system_in_the_selected_mode_scope_without_a_declared_variant` | The shape regex is checked by hand in `has_shape`. |
| TintedSchemeTest.kt | hostile and benign metadata render identical bytes in $mode (2) | `hostile_and_benign_metadata_render_identical_bytes_in_mode` | |
| TintedSchemeTest.kt | hostile metadata is absent from the rendered $mode stylesheet (2) | `hostile_metadata_is_absent_from_the_rendered_mode_stylesheet` | |
| TintedSchemeTest.kt | rejects a missing $key (4) | `rejects_a_missing_key` | `withoutKey` uses `kt::lines`, as Kotlin uses `lineSequence`. |
| TintedSchemeTest.kt | rejects an entirely absent document | `rejects_an_entirely_absent_document` | |
| TintedSchemeTest.kt | rejects a missing palette before an unsupported system | `rejects_a_missing_palette_before_an_unsupported_system` | |
| TintedSchemeTest.kt | rejects a missing author before an unsupported variant | `rejects_a_missing_author_before_an_unsupported_variant` | |
| TintedSchemeTest.kt | accepts the $system system as PLAIN (2) | `accepts_the_system_system_as_plain` | |
| TintedSchemeTest.kt | accepts the $system system as DQ (2) | `accepts_the_system_system_as_dq` | |
| TintedSchemeTest.kt | rejects unsupported system $token as $form (8) | `rejects_unsupported_system_token_as_form` | |
| TintedSchemeTest.kt | rejects unsupported quoted system content $index (4) | `rejects_unsupported_quoted_system_content_index` | |
| TintedSchemeTest.kt | rejects a non-breaking space retained in a PLAIN system | `rejects_a_non_breaking_space_retained_in_a_plain_system` | |
| TintedSchemeTest.kt | rejects unsupported variant $token as $form (6) | `rejects_unsupported_variant_token_as_form` | |
| TintedSchemeTest.kt | rejects unsupported quoted variant content $index (4) | `rejects_unsupported_quoted_variant_content_index` | |
| TintedSchemeTest.kt | rejects a BOM retained in a PLAIN variant | `rejects_a_bom_retained_in_a_plain_variant` | |
| TintedSchemeTest.kt | accepts a canonical quoted slug $slug (4) | `accepts_a_canonical_quoted_slug_slug` | |
| TintedSchemeTest.kt | accepts a canonical PLAIN slug $slug (2) | `accepts_a_canonical_plain_slug_slug` | |
| TintedSchemeTest.kt | rejects a malformed quoted slug $index (11) | `rejects_a_malformed_quoted_slug_index` | |
| TintedSchemeTest.kt | rejects a malformed PLAIN slug $index (5) | `rejects_a_malformed_plain_slug_index` | |
| TintedSchemeTest.kt | rejects known system validation before variant and slug in file order | `rejects_known_system_validation_before_variant_and_slug_in_file_order` | |
| TintedSchemeTest.kt | rejects known variant validation before an earlier slug | `rejects_known_variant_validation_before_an_earlier_slug` | |
| TintedSchemeTest.kt | rejects slug validation before palette colors | `rejects_slug_validation_before_palette_colors` | |
| TintedSchemeTest.kt | rejects a palette key named like a top-level key before its missing slot | `rejects_a_palette_key_named_like_a_top_level_key_before_its_missing_slot` | |
| TintedSchemeTest.kt | accepts a top-level key named like a palette slot | `accepts_a_top_level_key_named_like_a_palette_slot` | |
| TintedSchemeTest.kt | rejects the first extra palette key in file order | `rejects_the_first_extra_palette_key_in_file_order` | |
| TintedSchemeTest.kt | rejects lowercase slot letters as unexpected keys | `rejects_lowercase_slot_letters_as_unexpected_keys` | |
| TintedSchemeTest.kt | rejects uppercase slot prefixes as unexpected keys | `rejects_uppercase_slot_prefixes_as_unexpected_keys` | |
| TintedSchemeTest.kt | rejects an extended slot in a Base16 palette | `rejects_an_extended_slot_in_a_base16_palette` | |
| TintedSchemeTest.kt | rejects a missing $label (6) | `rejects_a_missing_label` | |
| TintedSchemeTest.kt | rejects extra slot validation before an earlier invalid color | `rejects_extra_slot_validation_before_an_earlier_invalid_color` | |
| TintedSchemeTest.kt | rejects missing slot validation before an earlier invalid color | `rejects_missing_slot_validation_before_an_earlier_invalid_color` | |
| TintedSchemeTest.kt | rejects noncanonical hex spelling $index (6) | `rejects_noncanonical_hex_spelling_index` | |
| TintedSchemeTest.kt | rejects invalid hex with $label (19) | `rejects_invalid_hex_with_label` | |
| TintedSchemeTest.kt | accepts mixed-case six-digit slot hex | `accepts_mixed_case_six_digit_slot_hex` | |
| TintedSchemeTest.kt | renders uppercase Base24 source hex as exact lowercase values | `renders_uppercase_base24_source_hex_as_exact_lowercase_values` | |
| TintedSchemeTest.kt | rejects invalid hex at its own later entry | `rejects_invalid_hex_at_its_own_later_entry` | |
| TintedSchemeTest.kt | accepts matching $variant variant as $form (4) | `accepts_matching_variant_variant_as_form` | |
| TintedSchemeTest.kt | rejects a $variant variant selected as $other in $form (4) | `rejects_a_variant_variant_selected_as_other_in_form` | |
| TintedSchemeTest.kt | accepts no declared variant in either mode | `accepts_no_declared_variant_in_either_mode` | |
| TintedSchemeTest.kt | accepts no declared variant in a Base24 scheme | `accepts_no_declared_variant_in_a_base24_scheme` | |
| TintedSchemeTest.kt | accepts PLAIN values in a yml-shaped scheme | `accepts_plain_values_in_a_yml_shaped_scheme` | |
| TintedSchemeTest.kt | rejects a character defect before mode comparison | `rejects_a_character_defect_before_mode_comparison` | |
| TintedSchemeTest.kt | rejects a line defect before mode comparison | `rejects_a_line_defect_before_mode_comparison` | |
| TintedSchemeTest.kt | rejects a missing required field before mode comparison | `rejects_a_missing_required_field_before_mode_comparison` | |
| TintedSchemeTest.kt | rejects an unsupported system before mode comparison | `rejects_an_unsupported_system_before_mode_comparison` | |
| TintedSchemeTest.kt | rejects an extra palette key before mode comparison | `rejects_an_extra_palette_key_before_mode_comparison` | |
| TintedSchemeTest.kt | rejects a missing slot before mode comparison | `rejects_a_missing_slot_before_mode_comparison` | |
| TintedSchemeTest.kt | rejects a noncanonical hex spelling before mode comparison | `rejects_a_noncanonical_hex_spelling_before_mode_comparison` | |
| TintedSchemeTest.kt | rejects an invalid hex before mode comparison | `rejects_an_invalid_hex_before_mode_comparison` | |
| TintedSchemeTest.kt | accepts the measured CRLF hand text without a variant | `accepts_the_measured_crlf_hand_text_without_a_variant` | Reads `server/src/test/resources/tinted/scheme-oracle-cases.json` in place. |

## TintedSchemeOracleTest.kt

All rows are `domain/theming/TintedSchemeOracleTest.kt`; all Rust tests are in tinted_scheme.rs, module `oracle`.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| TintedSchemeOracleTest.kt | the scheme oracle record matches its sources | `the_scheme_oracle_record_matches_its_sources` (ignored), plus the extra `the_scheme_oracle_record_matches_its_self_contained_sources` | Needs the corpus. The extra test runs by default and checks every comparison that needs no corpus. |
| TintedSchemeOracleTest.kt | every pinned corpus scheme converts like the Tinted template | `every_pinned_corpus_scheme_converts_like_the_tinted_template` (ignored) | Needs the corpus. |
| TintedSchemeOracleTest.kt | hand-written edge cases match the builder and their expected verdict | `hand_written_edge_cases_match_the_builder_and_their_expected_verdict` (ignored), plus the extra `hand_written_self_contained_edge_cases_match_the_builder_and_their_expected_verdict` | Needs the corpus for 164 of the 190 hand cases. The extra test runs by default on the 26 that carry their own text. |
| TintedSchemeOracleTest.kt | generated edge cases never accept what the builder rejects | `generated_edge_cases_never_accept_what_the_builder_rejects` (ignored) | Needs the corpus. Fuzz edit offsets are applied in UTF-16 units. |
| TintedSchemeOracleTest.kt | the rule groups partition the rules and the hand cases name every rule | `the_rule_groups_partition_the_rules_and_the_hand_cases_name_every_rule` | Needs only the JSON records. |
| TintedSchemeOracleTest.kt | every builder-accepted rejection is a documented witness of its rule class | `every_builder_accepted_rejection_is_a_documented_witness_of_its_rule_class` (ignored) | Needs the corpus to build the corpus-based hand texts. |

The ignored tests need the pinned Tinted corpus, which Gradle downloads (`:frontend:tintedCorpusSetup`) and Cargo cannot
fetch yet. Run them with the corpus parent directory, as the Kotlin system property takes it:

```text
PLAINBASE_TEST_TINTED_CORPUS=<repo>/frontend/build/tinted/corpus cargo test -p plainbase-domain -- --ignored
```

Without the variable they panic rather than pass.

## Tests in other packages

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| nativeTest/frameworks/filesystem/LocalThemeStylesheetsNativeTest.kt | themesDirectorySchemeWithNonAsciiAuthorConverts | `local_theme_stylesheets::tests::native::themes_directory_scheme_with_non_ascii_author_converts` | The Rust test in `plainbase-fs` checks the same assertion as `fs/filesystem.md:84`. The filesystem adapter strips the BOM, preserves the scheme bytes and returns the exact light CSS. The extra `tinted_scheme.rs` test `themes_directory_scheme_with_non_ascii_author_converts` feeds the Kotlin test's CRLF base24 scheme text with uppercase hex and a non-ASCII author to `TintedSchemes::convert` in light mode and asserts the exact expected CSS. |
| nativeTest/frameworks/filesystem/LocalThemeStylesheetsNativeTest.kt | lineSeparatorInSchemeFallsBack | `local_theme_stylesheets::tests::native::line_separator_in_scheme_falls_back` | The Rust test in `plainbase-fs` checks the same assertion as `fs/filesystem.md:85`. The filesystem adapter serves the expected light CSS before the U+2028 rewrite and the built-in bytes afterward. |
| frameworks/filesystem/LocalThemeStylesheetsTest.kt | the remaining 54 `test(` declarations | deferred | See the completed filesystem ports for [nonempty bundled resources](../fs/filesystem.md#L7) and [missing resource names](../fs/filesystem.md#L8). |
| frameworks/filesystem/ThemeWarningThrottleTest.kt | all 11 `test(` declarations | deferred | They exercise the filesystem adapter's warning throttle. |
| frameworks/config/ThemeSelectionConfigTest.kt | all 25 `test(` declarations | deferred | Each declaration has its own row in `config/config.md` (lines 158-182), which records its port or its blocker. This aggregate stays deferred until none of them is deferred there. |
| frameworks/ktor/ThemeEndpointTest.kt | all 6 `test(` declarations | `theme_endpoint` | All six test groups pass on the composed fixture: `mode_get_path_serves_exact_css` and `mode_get_path_with_a_query_serves_the_same_exact_css` (nine each), `mode_method_path_allows_only_get_with_an_empty_405` (45), `mode_head_path_allows_only_get_with_an_empty_405` (nine), `off_bundled_get_path_serves_its_complete_definition_or_empty_override` (three), and `off_get_a_throwing_theme_port_keeps_both_response_headers_on_the_500` (one). See the [HTTP route ledger](../http/ktor-routes.md#theme-endpoint). |
| frameworks/ktor/ThemeNamespaceTest.kt | all 6 `test(` declarations | `theme_namespace` | All 60 `$method $path is fail-closed` cases pass in `theme_namespace::method_path_is_fail_closed`. All 42 `$path cannot expose fallback bytes` cases pass in `theme_namespace::path_cannot_expose_fallback_bytes`. All 168 `$method $path is a namespace neighbour` cases pass in `theme_namespace::method_path_is_a_namespace_neighbour`. All 63 `$method $path has its observed encoded routing family` cases pass in `theme_namespace::method_path_has_its_observed_encoded_routing_family`. All three generic sheet cases pass in `theme_namespace::the_generic_sheet_has_exact_cache_policy_and_canonical_classpath_bytes`. All nine `$path keeps Cache-Control absent` cases pass in `theme_namespace::path_keeps_cache_control_absent`. See the [HTTP route ledger](../http/ktor-routes.md#theme-namespace). |

Theming types appear only as fixture values in `frameworks/ktor/GuardedApplicationFactoryTest.kt`,
`frameworks/ktor/RestHarness.kt`, `frameworks/ktor/AuthRouteHarness.kt`, `domain/service/IndexBuilderCheckpointTest.kt`,
`nativeTest/frameworks/ktor/NativeRestWiring.kt` and the other `LocalThemeStylesheetsNativeTest.kt` tests, and as
source text in `RuntimeCompositionArchitectureTest.kt`; those tests have other subjects and get no rows.

## Extra Rust tests

These Rust-only differential tests pin the named private Kotlin regex in
`server/src/main/kotlin/com/plainbase/domain/theming/TintedScheme.kt` (`TintedSchemes`). Each checks JVM
acceptance and captures against `tests/fixtures/regex/tinted-regex.tsv` and asserts its exact row count.
The shared reader and regeneration/reduction instructions are in `src/regex_oracle.rs`; paths are relative
to `server-rs/crates/plainbase-domain`.

| Rust test in tinted_scheme.rs | Kotlin regex | Rows |
| --- | --- | --- |
| `jvm_regex_top_entry` | `TintedSchemes.topEntry` | 1690 |
| `jvm_regex_palette_entry` | `TintedSchemes.paletteEntry` | 1610 |
| `jvm_regex_quoted` | `TintedSchemes.quoted` | 2798 |
| `jvm_regex_trail` | `TintedSchemes.trail` | 1811 |
| `jvm_regex_empty` | `TintedSchemes.empty` | 1673 |
| `jvm_regex_canonical_hex` | `TintedSchemes.canonicalHex` | 2382 |
| `jvm_regex_builder_hex` | `TintedSchemes.builderHex` | 2379 |

The Rust-only `tinted_scheme.rs` test `oracle::fixture_json_preserves_source_order` pins the Kotlin
`JsonObject` source-key iteration order (`rules`, `hand`, `fuzz`) for `scheme-oracle-cases.json` through
the Rust fixture reader. It pins no regex.

These pin behavior that the Kotlin tests reach only indirectly. Their expected values were recorded from the JDK
(25.0.2) or from the compiled Kotlin converter.

- theme_selection.rs `override_alias_folds_long_s_like_the_jdk`: `equalsIgnoreCase` matches U+017F to `s`.
- tinted_scheme.rs `reserved_words_ignore_non_ascii_lookalikes`: the plain-value reserved-word check.
- tinted_scheme.rs `renders_exact_declarations_for_distinct_slot_colors`: exact CSS bytes, including Base16
  fallbacks.
- tinted_scheme.rs `matchers_follow_java_regex_semantics`: Java `.` and `$` edges that `convert` cannot reach.
- tinted_scheme.rs `themes_directory_scheme_with_non_ascii_author_converts`: see the native test row above.
- tinted_scheme.rs `oracle::the_scheme_oracle_record_matches_its_self_contained_sources` and
  `oracle::hand_written_self_contained_edge_cases_match_the_builder_and_their_expected_verdict`: see the oracle rows.
