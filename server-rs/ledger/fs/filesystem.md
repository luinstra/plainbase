# Ledger: fs/filesystem

One row per Kotlin test assigned to or directly exercising this unit. Parameterized Kotlin names retain their placeholders unless a case has a distinct disposition.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalThemeStylesheetsTest.kt | embedded theme builtins contain both complete nonempty bundled resources | `local_theme_stylesheets::embedded_theme_builtins_contain_both_complete_nonempty_bundled_resources` | The fixture-backed embedded light and dark builtins each match the complete resource bytes and are nonempty. |
| LocalThemeStylesheetsTest.kt | a missing embedded $missing refuses with its resource name | `local_theme_stylesheets::a_missing_embedded_plainbase_plainbase_theme_light_css_refuses_with_its_resource_name`, `local_theme_stylesheets::a_missing_embedded_plainbase_plainbase_theme_dark_css_refuses_with_its_resource_name` | A table with only the opposite stylesheet returns the typed startup failure and names the missing resource in its message. |
| LocalThemeStylesheetsTest.kt | a selected $mode definition reads the DATA_DIR root leaf exactly | `local_theme_stylesheets::tests::a_selected_mode_definition_reads_the_data_dir_root_leaf_exactly` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a leaf present only under themes is missing at the DATA_DIR root | `local_theme_stylesheets::tests::a_leaf_present_only_under_themes_is_missing_at_the_data_dir_root` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a selected themes CSS leaf is served exactly in $mode | `local_theme_stylesheets::tests::a_selected_themes_css_leaf_is_served_exactly_in_mode` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a scheme without a variant is served in $mode | `local_theme_stylesheets::tests::a_scheme_without_a_variant_is_served_in_mode` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a selected themes/dracula.yaml is converted through the domain parser | `local_theme_stylesheets::tests::a_selected_name_is_converted_through_the_domain_parser` | Ported using the existing contrib upstream Dracula fixture; SHA-256 matches scheme-oracle.json exactly. |
| LocalThemeStylesheetsTest.kt | a selected dracula.yaml is converted through the domain parser | `local_theme_stylesheets::tests::a_selected_name_is_converted_through_the_domain_parser` | Ported using the existing contrib upstream Dracula fixture; SHA-256 matches scheme-oracle.json exactly. |
| LocalThemeStylesheetsTest.kt | a selected cyber.yml is converted through the domain parser | `local_theme_stylesheets::tests::a_selected_cyber_yml_is_converted_through_the_domain_parser` | Ported with the same inputs and expected values as an ignored test: it reads base16/cyberpunk.yml from the pinned corpus at `PLAINBASE_TEST_TINTED_CORPUS`/corpusCommit (frontend/build/tinted/corpus), as the domain oracle tests do; run with `-- --ignored`. |
| LocalThemeStylesheetsTest.kt | a missing themes directory reports missing for its selected leaf | `local_theme_stylesheets::tests::a_missing_themes_directory_reports_missing_for_its_selected_leaf` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a symlinked themes directory is not regular and serves the builtin | `local_theme_stylesheets::tests::a_symlinked_themes_directory_is_not_regular_and_serves_the_builtin` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a regular file named themes is not regular for a selected nested leaf | `local_theme_stylesheets::tests::a_regular_file_named_themes_is_not_regular_for_a_selected_nested_leaf` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a selected directory leaf under real themes is not regular | `local_theme_stylesheets::tests::a_selected_directory_leaf_under_real_themes_is_not_regular` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a symlinked DATA_DIR with a real themes directory is accepted | `local_theme_stylesheets::tests::a_symlinked_data_dir_with_a_real_themes_directory_is_accepted` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a selected symlinked scheme leaf under real themes is not regular | `local_theme_stylesheets::tests::a_selected_symlinked_scheme_leaf_under_real_themes_is_not_regular` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a missing scheme falls back before conversion | `local_theme_stylesheets::tests::a_missing_scheme_falls_back_before_conversion` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a scheme with $reason falls back before conversion in either mode | `local_theme_stylesheets::tests::a_scheme_with_reason_falls_back_before_conversion_in_either_mode` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a corpus scheme with $label converts to the original output | `local_theme_stylesheets::tests::a_corpus_scheme_with_label_converts_to_the_original_output` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a same-size same-mtime scheme edit is converted on the next read | `local_theme_stylesheets::tests::a_same_size_same_mtime_scheme_edit_is_converted_on_the_next_read` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a dark scheme selected for light serves the light builtin | `local_theme_stylesheets::tests::a_dark_scheme_selected_for_light_serves_the_light_builtin` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | the fixed override reads custom.css directly from DATA_DIR | `local_theme_stylesheets::tests::the_fixed_override_reads_custom_css_directly_from_data_dir` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | an unselected $mode definition serves its distinct builtin exactly | `local_theme_stylesheets::tests::an_unselected_mode_definition_serves_its_distinct_builtin_exactly` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | an absent override is an empty sheet with a missing read category | `local_theme_stylesheets::tests::an_absent_override_is_an_empty_sheet_with_a_missing_read_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | exactly 262144 bytes are served without padding or truncation | `local_theme_stylesheets::tests::exactly_262144_bytes_are_served_without_padding_or_truncation` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | 262145 bytes fall back with the oversize category | `local_theme_stylesheets::tests::_262145_bytes_fall_back_with_the_oversize_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a BOM plus 262141 bytes fits the cap and serves only the payload | `local_theme_stylesheets::tests::a_bom_plus_262141_bytes_fits_the_cap_and_serves_only_the_payload` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a BOM plus 262142 bytes exceeds the cap including its BOM | `local_theme_stylesheets::tests::a_bom_plus_262142_bytes_exceeds_the_cap_including_its_bom` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a cap-sized file ending in a complete three-byte character is served exactly | `local_theme_stylesheets::tests::a_cap_sized_file_ending_in_a_complete_three_byte_character_is_served_exactly` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | one leading BOM is stripped from the served definition | `local_theme_stylesheets::tests::one_leading_bom_is_stripped_from_the_served_definition` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a BOM-only file falls back with the empty category | `local_theme_stylesheets::tests::a_bom_only_file_falls_back_with_the_empty_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a BOM followed by CSS whitespace falls back with the empty category | `local_theme_stylesheets::tests::a_bom_followed_by_css_whitespace_falls_back_with_the_empty_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a double BOM serves exactly its second BOM | `local_theme_stylesheets::tests::a_double_bom_serves_exactly_its_second_bom` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a non-leading U+FEFF is served unchanged | `local_theme_stylesheets::tests::a_non_leading_u_feff_is_served_unchanged` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a zero-byte file falls back with the empty category | `local_theme_stylesheets::tests::a_zero_byte_file_falls_back_with_the_empty_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | all five CSS whitespace bytes alone fall back with the empty category | `local_theme_stylesheets::tests::all_five_css_whitespace_bytes_alone_fall_back_with_the_empty_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | NBSP alone is served as nonempty UTF-8 | `local_theme_stylesheets::tests::nbsp_alone_is_served_as_nonempty_utf_8` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | comment-only CSS is served exactly | `local_theme_stylesheets::tests::comment_only_css_is_served_exactly` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a lone continuation byte falls back with the invalid UTF-8 category | `local_theme_stylesheets::tests::a_lone_continuation_byte_falls_back_with_the_invalid_utf_8_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | an overlong sequence falls back with the invalid UTF-8 category | `local_theme_stylesheets::tests::an_overlong_sequence_falls_back_with_the_invalid_utf_8_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a surrogate encoding falls back with the invalid UTF-8 category | `local_theme_stylesheets::tests::a_surrogate_encoding_falls_back_with_the_invalid_utf_8_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a truncated sequence at EOF falls back with the invalid UTF-8 category | `local_theme_stylesheets::tests::a_truncated_sequence_at_eof_falls_back_with_the_invalid_utf_8_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a UTF-16LE BOM falls back with the invalid UTF-8 category | `local_theme_stylesheets::tests::a_utf_16le_bom_falls_back_with_the_invalid_utf_8_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | the bundled-only port serves both complete definitions and an empty override | not applicable | Already ported in plainbase-domain theme_stylesheets::tests::the_bundled_only_port_serves_both_complete_definitions_and_an_empty_override; no filesystem adapter is exercised. |
| LocalThemeStylesheetsTest.kt | a selected symlink to a file inside DATA_DIR falls back as not regular | `local_theme_stylesheets::tests::a_selected_symlink_to_a_file_inside_data_dir_falls_back_as_not_regular` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a selected symlink to a file outside DATA_DIR falls back as not regular | `local_theme_stylesheets::tests::a_selected_symlink_to_a_file_outside_data_dir_falls_back_as_not_regular` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a dangling selected symlink is not regular rather than missing | `local_theme_stylesheets::tests::a_dangling_selected_symlink_is_not_regular_rather_than_missing` | Ported with the same expected values; the link target is the relative `missing.css` instead of the absolute `data/missing.css`, the same missing file. |
| LocalThemeStylesheetsTest.kt | a directory named as the selected stylesheet falls back as not regular | `local_theme_stylesheets::tests::a_directory_named_as_the_selected_stylesheet_falls_back_as_not_regular` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a symlinked DATA_DIR is the trusted base for a regular selected leaf | `local_theme_stylesheets::tests::a_symlinked_data_dir_is_the_trusted_base_for_a_regular_selected_leaf` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | an override with $reason produces an empty sheet and its exact read category | `local_theme_stylesheets::tests::an_override_with_reason_produces_an_empty_sheet_and_its_exact_read_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a directory override produces an empty sheet and the not regular category | `local_theme_stylesheets::tests::a_directory_override_produces_an_empty_sheet_and_the_not_regular_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a symlinked override warns and produces an empty sheet with the not regular category | `local_theme_stylesheets::tests::a_symlinked_override_warns_and_produces_an_empty_sheet_with_the_not_regular_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | an override open failure produces an empty sheet and the unreadable category | `local_theme_stylesheets::tests::an_override_open_failure_produces_an_empty_sheet_and_the_unreadable_category` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a missing override logs nothing | `local_theme_stylesheets::tests::a_missing_override_logs_nothing` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | an empty override logs nothing | `local_theme_stylesheets::tests::an_empty_override_logs_nothing` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a replacement before channel open serves the complete new bytes | `local_theme_stylesheets::tests::a_replacement_before_channel_open_serves_the_complete_new_bytes` | Ported with the same inputs and expected values, including the Kotlin precondition `isRegularFile(path, NOFOLLOW_LINKS)` before the read. Seen red with the selected file made a symlink to a regular file. |
| LocalThemeStylesheetsTest.kt | a replacement after channel open serves the old bytes then the fresh bytes | `local_theme_stylesheets::tests::a_replacement_after_channel_open_serves_the_old_bytes_then_the_fresh_bytes` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | growth after the precheck is measured by the channel and rejected as oversize | `local_theme_stylesheets::tests::growth_after_the_precheck_is_measured_by_the_channel_and_rejected_as_oversize` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a symlink swapped in after the precheck is unreadable and never serves its sentinel | `local_theme_stylesheets::tests::a_symlink_swapped_in_after_the_precheck_is_unreadable_and_never_serves_its_sentinel` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | zero-length channel reads continue until the complete stylesheet is served | `local_theme_stylesheets::tests::zero_length_channel_reads_continue_until_the_complete_stylesheet_is_served` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | injected open unreadability falls back for both public sheets without echoing its message | `local_theme_stylesheets::tests::injected_open_unreadability_falls_back_for_both_public_sheets_without_echoing_its_message` | Ported with the same inputs and expected values, including the Kotlin no-follow `isRegularFile` preconditions on both files; the exact-message assertion covers `shouldNotContain "injected"`. Each precondition was seen red with its file made a symlink to a regular file. |
| LocalThemeStylesheetsTest.kt | a successful read closes its channel exactly once | `local_theme_stylesheets::tests::a_successful_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values. The opener counts successful opens, as Kotlin's `delegates` list does: exactly one open and one close. Seen red with an extra open that is never closed. |
| LocalThemeStylesheetsTest.kt | an oversize read closes its channel exactly once | `local_theme_stylesheets::tests::an_oversize_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values. The opener counts successful opens, as Kotlin's `delegates` list does: exactly one open and one close. Seen red with an extra open that is never closed. |
| LocalThemeStylesheetsTest.kt | an invalid UTF-8 read closes its channel exactly once | `local_theme_stylesheets::tests::an_invalid_utf_8_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values. The opener counts successful opens, as Kotlin's `delegates` list does: exactly one open and one close. Seen red with an extra open that is never closed. |
| LocalThemeStylesheetsTest.kt | an empty read closes its channel exactly once | `local_theme_stylesheets::tests::an_empty_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values. The opener counts successful opens, as Kotlin's `delegates` list does: exactly one open and one close. Seen red with an extra open that is never closed. |
| LocalThemeStylesheetsTest.kt | a mid-read IOException closes its channel exactly once and is unreadable | `local_theme_stylesheets::tests::a_mid_read_ioexception_closes_its_channel_exactly_once_and_is_unreadable` | Ported with the same inputs and expected values. The opener counts successful opens, as Kotlin's `delegates` list does: exactly one open and one close, two delegated bytes in two reads, and the unreadable result. Seen red with an extra open that is never closed. |
| LocalThemeStylesheetsTest.kt | same-size same-mtime replacement deletion and recreation are read freshly | `local_theme_stylesheets::tests::same_size_same_mtime_replacement_deletion_and_recreation_are_read_freshly` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | the first eligible failure logs one warning immediately | `local_theme_stylesheets::tests::the_first_eligible_failure_logs_one_warning_immediately` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | an override failure names custom.css once | `local_theme_stylesheets::tests::an_override_failure_names_custom_css_once` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | $label logs its exact sanitized scheme reason and serves the builtin | `local_theme_stylesheets::tests::label_logs_its_exact_sanitized_scheme_reason_and_serves_the_builtin` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | scheme and CSS failures share the warning window with scheme first $schemeFirst | `local_theme_stylesheets::tests::scheme_and_css_failures_share_the_warning_window_with_scheme_first_scheme_first` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | the shared warning boundary is inclusive at sixty seconds | `local_theme_stylesheets::tests::the_shared_warning_boundary_is_inclusive_at_sixty_seconds` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | dark light and override failures share one warning window | `local_theme_stylesheets::tests::dark_light_and_override_failures_share_one_warning_window` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | a successful read leaves the first warning deadline intact | `local_theme_stylesheets::tests::a_successful_read_leaves_the_first_warning_deadline_intact` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | a missing override consumes no warning opportunity | `local_theme_stylesheets::tests::a_missing_override_consumes_no_warning_opportunity` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | suppressed failures are reported once and restart in the next window | `local_theme_stylesheets::tests::suppressed_failures_are_reported_once_and_restart_in_the_next_window` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | concurrent eligible failures elect one warning across fifty fresh adapters | `local_theme_stylesheets::tests::concurrent_eligible_failures_elect_one_warning_across_fifty_fresh_adapters` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| ThemeWarningThrottleTest.kt | warnings exclude filesystem paths stylesheet bytes and attached throwables | `local_theme_stylesheets::tests::warnings_exclude_filesystem_paths_stylesheet_bytes_and_attached_throwables` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | themesDirectorySchemeWithNonAsciiAuthorConverts | `local_theme_stylesheets::tests::native::themes_directory_scheme_with_non_ascii_author_converts` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | lineSeparatorInSchemeFallsBack | `local_theme_stylesheets::tests::native::line_separator_in_scheme_falls_back` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | symlinkedThemesDirectoryIsNotRegular | `local_theme_stylesheets::tests::native::symlinked_themes_directory_is_not_regular` | Ported with the same inputs and expected values in its own body, including the native precondition `Files.isRegularFile(data.resolve(leaf.value))` (the leaf is reachable through the symlink). Seen red with the leaf missing from the link's target. |
| LocalThemeStylesheetsNativeTest.kt | selectedSymlinkToFileIsNotRegular | `local_theme_stylesheets::tests::native::selected_symlink_to_file_is_not_regular` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | danglingSelectedSymlinkIsNotRegular | `local_theme_stylesheets::tests::native::dangling_selected_symlink_is_not_regular` | Delegates to `a_dangling_selected_symlink_is_not_regular_rather_than_missing` (relative `missing.css` link target, the same missing file). |
| LocalThemeStylesheetsNativeTest.kt | selectedDirectoryIsNotRegular | `local_theme_stylesheets::tests::native::selected_directory_is_not_regular` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | symlinkedDataDirectoryServesRegularSelectedLeaf | `local_theme_stylesheets::tests::native::symlinked_data_directory_serves_regular_selected_leaf` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | symlinkSwappedAfterPrecheckIsUnreadable | `local_theme_stylesheets::tests::native::symlink_swapped_after_precheck_is_unreadable` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | oneLeadingUtf8BomIsStripped | `local_theme_stylesheets::tests::native::one_leading_utf8_bom_is_stripped` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | malformedUtf8IsRejectedWithoutReplacement | `local_theme_stylesheets::tests::native::malformed_utf8_is_rejected_without_replacement` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | exactCapIncludingBomServesTheCompletePayload | `local_theme_stylesheets::tests::native::exact_cap_including_bom_serves_the_complete_payload` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsNativeTest.kt | oneByteBeyondCapIncludingBomIsOversize | `local_theme_stylesheets::tests::native::one_byte_beyond_cap_including_bom_is_oversize` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| FileAtomicsRealNativeTest.kt | createLink hardlinks the target with the full content | `file_atomics::tests::create_link_hardlinks_the_target_with_the_full_content` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| FileAtomicsRealNativeTest.kt | atomicMove renames the source onto the target, replacing it | `file_atomics::tests::atomic_move_renames_the_source_onto_the_target_replacing_it` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| FileAtomicsRealNativeTest.kt | copyReplace copies the source over an existing target | `file_atomics::tests::copy_replace_copies_the_source_over_an_existing_target` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| FileAtomicsRealNativeTest.kt | a symlink's real path escapes the content root under native-image | `absence_convergence::a_symlinks_real_path_escapes_the_content_root_under_native_image` | Ported with the same inputs: a symlink from one temp dir to another; asserts the canonicalized link does not start with the canonicalized root (both sides canonicalized, as the system temp directory can sit behind a symlink). Kotlin returns early when the symlink cannot be created; the Rust test fails instead. The in-crate `file_atomics::tests::copy_replace_follows_a_source_symlink_outside_the_content_root` now asserts the same precondition before its copy (the link's canonical target is not under the canonical root), then follows the link and copies its bytes; pointing the link inside the root turned that assertion red (`evidence-aa-convergence/red-m1-symlink-pointed-inside-the-root.log`). |
| ThemeEndpointTest.kt | $mode GET $path serves exact CSS | `theme_endpoint::mode_get_path_serves_exact_css` | All nine cases pass on the composed fixture. OFF, enforced BUILTIN and enforced PROXY each check the exact selected light, bundled dark and custom CSS bytes, HTTP 200, the three exact header lists and the absence of ETag and Last-Modified. |
| ThemeEndpointTest.kt | $mode GET $path with a query serves the same exact CSS | `theme_endpoint::mode_get_path_with_a_query_serves_the_same_exact_css` | All nine `?v=1` cases pass on the composed fixture. OFF, enforced BUILTIN and enforced PROXY each check the exact selected light, bundled dark and custom CSS bytes, HTTP 200, the three exact header lists and the absence of ETag and Last-Modified. |
| ThemeNamespaceTest.kt | $method $path has its observed encoded routing family | `theme_namespace::method_path_has_its_observed_encoded_routing_family` | All 63 cases pass on the composed fixture. All seven methods in OFF, enforced BUILTIN and enforced PROXY cover all three encoded paths. PROXY OPTIONS returns 405 with `Allow: GET` on both encoded endpoint spellings and a JSON 404 `not_found` on the encoded dot-segment path, each with one `Cache-Control: no-store` and one `X-Content-Type-Options: nosniff`. |
| LocalContentStoreExoticFsTest.kt | a pass-through FileAtomics behaves identically to the production default | `local_content_store::write::tests::a_pass_through_file_atomics_behaves_identically_to_the_production_default` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | asset write fails closed when hardlinks are unavailable | `local_content_store::write::tests::asset_write_fails_closed_when_hardlinks_are_unavailable` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | page create falls back to reserve-then-move and lands the full bytes | `local_content_store::write::tests::page_create_falls_back_to_reserve_then_move_and_lands_the_full_bytes` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | the fallback's 0-byte reservation is observable when the content move begins | `local_content_store::write::tests::the_fallbacks_0_byte_reservation_is_observable_when_the_content_move_begins` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | a move failure on the fallback deletes the reservation and does not wedge the path | `local_content_store::write::tests::a_move_failure_on_the_fallback_deletes_the_reservation_and_does_not_wedge_the_path` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | the copy+delete fallback lands the full bytes for write and CAS | `local_content_store::write::tests::the_copy_delete_fallback_lands_the_full_bytes_for_write_and_cas` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | a CAS copy-fallback failure reports Unreadable with targetMutated = true and leaves the target mutated on disk | `local_content_store::write::tests::a_cas_copy_fallback_failure_reports_unreadable_with_target_mutated_true_and_leaves_the_target_mutated_on_disk` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | a racing page create preserves the winning file and cleans up its temporary file | `local_content_store::write::tests::a_racing_page_create_preserves_the_winning_file_and_cleans_up_its_temporary_file` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | a racing asset create preserves the winning file and cleans up its temporary file | `local_content_store::write::tests::a_racing_asset_create_preserves_the_winning_file_and_cleans_up_its_temporary_file` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreExoticFsTest.kt | an atomic CAS move failure reports the target as unmutated and cleans up its temporary file | `local_content_store::write::tests::an_atomic_cas_move_failure_reports_the_target_as_unmutated_and_cleans_up_its_temporary_file` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalDiscussionStoreTest.kt | a second create of the same id is exists | local_discussion_store::tests::a_second_create_of_the_same_id_is_exists | Checks exclusive creation, exact version tokens and FileAtomics link order. |
| LocalDiscussionStoreTest.kt | a failed marker link removes what the create wrote | local_discussion_store::tests::a_failed_marker_link_removes_what_the_create_wrote | Checks a clean rollback after marker-link failure and retention of the collection directory. |
| LocalDiscussionStoreTest.kt | a failed comment create in an existing discussion is not a residual | local_discussion_store::tests::a_failed_comment_create_in_an_existing_discussion_is_not_a_residual | Checks that a failed comment link leaves the marker and existing directory intact. |
| LocalDiscussionStoreTest.kt | a later put that exists rolls back and fails | local_discussion_store::tests::a_later_put_that_exists_rolls_back_and_fails | Checks rollback of an earlier put, retention of foreign bytes and the hard-link collision diagnostic. |
| LocalDiscussionStoreTest.kt | a failed rollback reports a residual | local_discussion_store::tests::a_failed_rollback_reports_a_residual | Checks the residual, retained comment and appended cleanup failure when deletion fails. |
| LocalDiscussionStoreTest.kt | create rollback leaves an identity-changed entry and reports a residual | local_discussion_store::tests::create_rollback_leaves_an_identity_changed_entry_and_reports_a_residual | Replaces a linked entry with identical bytes and mtime on a distinct inode, then checks retention and the residual. |
| LocalDiscussionStoreTest.kt | atomic move unavailable fails closed | local_discussion_store::tests::atomic_move_unavailable_fails_closed | An injected EXDEV preserves the old bytes, skips the copy fallback and leaves no temp. |
| LocalDiscussionStoreTest.kt | a root lost mid replace throws root unavailable | local_discussion_store::tests::a_root_lost_mid_replace_throws_root_unavailable | Deletes the root during a FileAtomics move and checks the typed `RootUnavailable`. |
| LocalDiscussionStoreNativeTest.kt | createIsExclusiveAndLinksTheMarkerLast | local_discussion_store::tests::create_is_exclusive_and_links_the_marker_last | Checks exclusive creation and the order of real FileAtomics links with the native fixture bytes. |
| ManagedRootsFileNativeTest.kt | the promote is atomic and a failed promote leaves the previous file intact | `plainbase-testkit` `config_managed_roots::the_promote_is_atomic_and_a_failed_promote_leaves_the_previous_file_intact` | Ported with this test's own input: the control-character refusal before any write leaves the previous file intact. See the [config ledger](../config/config.md#managed-roots-publication-and-transport-policy). |
| ManagedRootsFileNativeTest.kt | a filesystem with no ATOMIC_MOVE degrades to copy-replace rather than throwing | not applicable | "W3-17: the managed roots promote has no copy fallback". A failed rename, cross-device included, fails the promote and leaves `roots.toml` unchanged, which the Rust-only `plainbase-config` `managed_roots_file::tests::a_cross_device_promote_fails_and_leaves_the_previous_file_and_nothing_else` pins. See the [config ledger](../config/config.md#managed-roots-publication-and-transport-policy). |
| ManagedRootsFileNativeTest.kt | a copy-fallback that fails mid-write restores the previous roots dot conf byte-identically | not applicable | "W3-17: the managed roots promote has no copy fallback". There is no copy to fail midway. See the [config ledger](../config/config.md#managed-roots-publication-and-transport-policy). |
| ManagedRootsFileNativeTest.kt | a copy-fallback that fails on the FIRST promote leaves no partial roots dot conf behind | not applicable | "W3-17: the managed roots promote has no copy fallback". A failed first promote leaves no `roots.toml`, which the Rust-only `plainbase-config` `managed_roots_file::tests::a_cross_device_first_promote_fails_and_leaves_no_roots_file` pins. See the [config ledger](../config/config.md#managed-roots-publication-and-transport-policy). |
| ManagedRootsFileNativeTest.kt | a copy fallback that lands the WRONG BYTES while reporting success is caught, and the previous file restored | not applicable | "W3-17: the managed roots promote has no copy fallback". The check that the bytes landed stays after the rename, pinned by `plainbase-config` `managed_roots_file::tests::an_atomic_move_reporting_success_is_still_verified`. See the [config ledger](../config/config.md#managed-roots-publication-and-transport-policy). |
| ObjectMirrorApplyFailureTest.kt | GET-heal apply failure - map-absent CAS whose read-back heal write throws still resolves correctly, no NPE | `object_cas::get_heal_apply_failure_map_absent_cas_whose_read_back_heal_write_throws_still_resolves_correctly_no_npe` | Ported as an objectstore integration test using the shared FileAtomics seam. Only GET heal fails, then CAS writes and records the bucket ETag. |
| ObjectMirrorApplyFailureTest.kt | precondition read-back heal failure - Mismatch still serves the authoritative bucket bytes, entry stays absent | `object_cas::precondition_read_back_heal_failure_mismatch_still_serves_the_authoritative_bucket_bytes_entry_stays_absent` | Ported as an objectstore integration test using the shared FileAtomics seam. Failed heal leaves the ETag absent and Mismatch carries authoritative bytes. |
| ObjectMirrorApplyFailureTest.kt | hydrate-apply failure - boot does NOT fail on a single-key mirror-write error, the key stays absent | `object_hydrate::hydrate_apply_failure_boot_does_not_fail_on_a_single_key_mirror_write_error_the_key_stays_absent` | Native JVM test ported as an ordinary Rust objectstore integration test over the shared FileAtomics fault fixture. |
| ObjectContentStoreConcurrencyTest.kt | poll-apply failure (JVM FileAtomics fault-injection twin): one key's mirror write throws, is skipped (entry absent), and the batch continues for the other key | `plainbase-objectstore` `object_content_store_concurrency::poll_apply_failure_jvm_file_atomics_fault_injection_twin_one_keys_mirror_write_throws_is_skipped_entry_absent_and_the_batch_continues_for_the_other_key` | The FileAtomics failure preserves the failing file's old bytes and leaves its ETag absent while the other key applies. |

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| test/.../filesystem/LocalContentPolicyTest.kt | file eligibility independently enforces configured and legacy ancestor exclusions | `local_content_policy::tests::file_eligibility_independently_enforces_configured_and_legacy_ancestor_exclusions` | Ported with localContentPathPolicy; see the content policy section below. |
| test/.../filesystem/FileWatcherTest.kt | a legacy ignore glob matching the empty relative path does not skip the root registration | `file_watcher::tests::a_legacy_ignore_glob_matching_the_empty_relative_path_does_not_skip_the_root_registration` | Partial port. Same root, ignored directory and * glob, plus a write under the ignored directory; it pins that the ancestor glob check filters that write. It cannot observe the Kotlin assertion (the root is registered): with * every top-level entry is ignored too, so no callback can arrive either way, and the sentinel barrier proves only that the sentinel path is watched. FSEvents adds the root path at stream creation with no ignore decision. The registration-set assertion is ported for the Linux backend as `watch_backend::linux::tests::a_legacy_ignore_glob_matching_the_empty_relative_path_does_not_skip_the_root_registration`. |
| nativeTest/.../objectstore/S3WireKeyTreePathTest.kt | a dot-prefixed segment is ineligible - skipped by the funnel, never admitted | `mirror_key_funnel::tests::a_dot_prefixed_segment_is_ineligible_skipped_by_the_funnel_never_admitted` | The Rust test in `plainbase-objectstore` checks the same assertion as `objectstore/objectstore.md:19`. The real mirror funnel rejects the same three dot-prefixed paths. |
| test/.../objectstore/ObjectListReadCompletenessTest.kt | should retire prior pages while excluding assets and ignored or metadata descendants | `object_list_read_completeness::should_retire_prior_pages_while_excluding_assets_and_ignored_or_metadata_descendants` | The mirror key funnel applies the `IgnoreRules` dot rule to exclude `.hidden.md` from LIST. The scan excludes the metadata descendant. The binary asset and uppercase extension publish as assets with zero classified reads, both pages retire, and checkpoints and limbo clear. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | watching a temp tree sees a touched file and would schedule a rebuild | `local_content_store::watch_tests::watching_a_temp_tree_sees_a_touched_file_and_would_schedule_a_rebuild` | Same filesystem inputs and callback assertions through LocalContentStore.watch with an explicit disposable DATA_DIR for delivery sentinels. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | pre-close service failure stops the real poll worker after a held callback returns | not applicable | JDK WatchService fault seam. The Rust consumer and FIFO fence are tested with a held callback and queued break. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | real partial registration callback failure closes the raw WatchService | not applicable | JDK WatchService registration seam. `failed_initial_coverage_callback_closes_the_backend` keeps the backend cleanup invariant. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | native watcher close joins a held real callback worker | `local_content_store::watch_tests::native_watcher_close_joins_a_held_real_callback_worker` | Real LocalContentStore watch holds the native callback for a 500ms close observation. A thread-local exit flag on that worker proves it is still live during the hold and has exited when close returns. Callback completion is also asserted. Rust does not interrupt threads. |
| nativeTest/.../filesystem/MultiWatcherNativeTest.kt | a fixed permission returns the tree to WHOLE with NO restart - and the converging pass keeps running meanwhile | `file_watcher::tests::a_fixed_permission_returns_the_tree_to_whole_with_no_restart_and_the_converging_pass_keeps_running_meanwhile` | Non-root Linux permission fixture. The same live watcher drives an overflow pass while the branch is unreadable, then reports Whole and another overflow after in-place permission recovery. The test checks exactly Partial then Whole and asserts and prints the production prune and recovery messages. |

No standalone Kotlin IgnoreRules tests exist. Rust-only tests load 316 JDK oracle cases and 17 rule cases from
`plainbase-fs/tests/fixtures/glob/`. The oracle retains both macOS JDK 25 default results and NFC-normalized
non-CANON_EQ Unix translation results. The 15 combining-mark or ZWJ cases assert NFC/NFD equivalence and the latter
semantics. Recorded deviation: macOS refuses `*` on q + U+0303 and woman-ZWJ-laptop, `??` on q + U+0303, and `???` on
woman-ZWJ-laptop; the chosen code-point semantics accept them.

The differential checks 135 cases: 65 true matches, 32 false matches, 37 construction errors and one invalid path.
Every outcome, including the diagnostic description and index, equals both recorded JDK outcomes. `GlobError`'s
message follows `PatternSyntaxException.getMessage`: no caret line when the index is at or past the pattern's UTF-16
length, and tabs before the index pad with tabs. `\]` is quoted in the translated regex as Globs does, so a later
regex error index (`\][]`, index 13) matches the JDK.

Recorded deviation: every pattern containing `\N{` refuses construction with `GlobError`, even where the JDK would
quote that spelling. Four cases are explicitly marked `refused-named`, excluded from the differential and counted by
`named_character_escapes_refuse_the_entire_pattern`: three are JDK-accepted patterns, one is an unknown character name
that the JDK also refuses. The eager-construction test checks all 316 cases with an always-matching rule first, so a
later unsupported rule cannot be silently skipped. No Unicode-name table or dependency was added.

Recorded deviation: a glob class range whose end is a backslash refuses construction with `GlobError` ("Backslash class
range ends are unsupported", indexed at that backslash). Globs appends the range end raw, so the backslash escapes the
next regex class character: after the backslash Globs puts before another class character, `Pattern` parses `\d \D \s
\S \w \W \h \H \V`, property families, `\v` as vertical whitespace and `&&` intersections. JDK 25 matches `5` with
`[ -\\d]` and a newline with `[ -\\v]`, misses `a` with `[ab -\&&]`, and reports "Bad intersection syntax" for
`[ab -\\\&&]`. The rule also refuses spellings the JDK reads exactly as a range end (`[A-\x5A]`, `[A-\QZ\E]`), so
no regex escape or quote parser remains. A glob error anywhere in the pattern keeps the JDK's precedence, because
the refusal replaces regex compilation. 162 cases are marked `refused-backslash-range` and counted by
`backslash_class_range_ends_refuse_the_entire_pattern`: 68 are JDK-accepted patterns (34 true, 34 false) and 94 are
JDK construction errors. No production input reaches this family: every main Kotlin `IgnoreRules` construction uses
the empty default list. A one-time replay of 600,000 JDK 25 fuzz cases (not checked in) found no outcome or message
difference outside the two refused families.

Mutation verified: making only `Token::Star` accept `/` caused
`jvm_differential_matches_every_non_combining_non_zwj_case` to fail on `star-separator` (`*.md` against `docs/a.md`,
actual true, expected false). The production predicate was restored by editing before the final gates.

Mutation verified for the backslash-range and message changes, each restored before the final gates: dropping `]` from
the glob escape set failed `escaped-close-then-class-error` (index 12, expected 13); refusing at the range end instead
of after translation failed `backslash-range-missing-bracket`; disabling the refusal failed the refused-family,
message-layout and eager-construction tests; restoring the always-present caret failed on `[a-`; padding tabs with
spaces failed on `[!-` TAB `p-h]`.

## DataDirLock

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| DataDirLockTest.kt | close is idempotent, and the lock is genuinely released - a re-acquire still succeeds | `data_dir_lock::tests::close_is_idempotent_and_the_lock_is_genuinely_released_a_re_acquire_still_succeeds` | Same acquire, second-acquire refusal and successful reacquire after release. Consuming `release(self)` makes repeated explicit release unrepresentable; its following Drop is a no-op. |
| DataDirLockTest.kt | should close the real channel when tryLock fails with an Error | not applicable | The JVM test injects an `Error`. `data_dir_lock::tests::data_dir_lock_acquisition_error_wins_over_close_failure` checks explicit close of the opened file and propagation of the lock `io::Error`. |
| DataDirLockTest.kt | should preserve an Error when closing the real failed-acquisition channel also throws | not applicable | The JVM test inspects throwable identity and its suppressed exception. `data_dir_lock::tests::data_dir_lock_acquisition_error_wins_over_close_failure` injects both errors and checks that the lock error takes precedence. |
| DataDirLockNativeTest.kt | real failed acquisition closes its channel while preserving Error identity | not applicable | Same JVM Error cleanup seam; no JVM/native-image runtime in this crate. |
| frameworks/git/HistoryGateCheckTest.kt | DataDirLock is reacquirable after its holder closes | `data_dir_lock::tests::close_is_idempotent_and_the_lock_is_genuinely_released_a_re_acquire_still_succeeds` | Same inputs and expected values: a fresh DATA_DIR, `plainbase.lock` acquired, released, then reacquired successfully. The Rust test also checks the in-process refusal between them. |

Rust-only coverage: both markers, same-process and symlink-alias contention, independent Rust subprocesses in both
directions with release controls, duplicate opens followed by an independent child probe, independent fcntl probes in
both directions, and JDK FileChannel.tryLock in both directions (explicitly ignored until a JDK is selected). The source
scan reads Rust files under all workspace crates and requires the lock module as a positive control. Additional checks
pin parent creation, preservation of existing marker bytes and inode, propagation of filesystem failures, simultaneous
duplicate opens, independent markers and reverse nested release order. LockProbe.java is the spike's JDK primitive,
loaded from the fixture directory; it has direct execution instructions. No frozen oracle corpus is used.

Remaining integration coverage: admin, reindex and root-command exit codes/messages belong to their command adapters;
DATA_DIR exclusion by readers/walkers/watchers belongs to the composition root; real Kotlin/Rust server and CLI binary
interoperability belongs to the conformance harness; desktop owner-PID checks belong to desktop acceptance. Safe marker
identity, launch coordination and custody locks are outside this standard-tier implementation.

Error routing: acquisition and explicit release keep `io::Error` rather than converting to a domain Internal error.
Kotlin callers include AdminCommand.run's catch-all (logs `admin command failed`, reports `admin: unexpected failure`,
exit 1), ReindexCommand.run's catch-all (logs `reindex failed`, exit 1), RootCommand.runControlled's catch-all
(logs `root failed`, exit 1), and runServer's Throwable rethrow. AdoptCommand.run (RECORD and MATERIALIZE) has no
catch around the acquisition; like runServer's rethrow, the failure leaves `main` uncaught, so the JVM prints the
exception (its message names the path it failed on) on stderr and exits 1.
Those caller adapters retain their existing policies when ported. Every acquisition and explicit-release IO error
now carries its own path: the directory for parent creation, the marker for open, metadata, lock, unlock and close.
PermissionDenied, NotFound and AlreadyExists use the JDK path-only message; other errors use `path: reason`,
retaining the host's errno description. ErrorKind and the original IO cause remain available.
`data_dir_lock_io_failures_are_errors_rather_than_contention` pins two real faults for both markers, and
`data_dir_lock_wrapped_syscall_errors_keep_marker_path_kind_and_cause` pins six wrapped faults for both markers.
The path assertion first failed with the bare `Not a directory (os error 20)` message. The wrapper cases inject metadata, lock and unlock errors.
The close tests use real descriptors with injected errors. No invalid descriptor or failing network filesystem was induced.
Checked close reports errors on cross-process contention and explicit release. Release closes the owner and all parked descriptors under the registry mutex. The first parked descriptor close error surfaces in the owner's release result if the owner's close and unlock succeed. Drop discards parked close errors along with other cleanup errors and never panics.

Observed on macOS: removing the registry made the close/reacquire port and same-process/duplicate-open checks fail at
the second-acquire refusal assertion. Closing rather than parking on a registry hit made
`data_dir_lock_second_acquire_does_not_release_the_first_process_lock` fail: the independent fcntl child returned HELD
instead of REFUSED. The wrong-family flock mutation passed all 11 active lock tests and the selected JDK test on macOS,
which cannot distinguish the primitives; the coordinator must
run the independent fcntl and JDK cases with that mutation on Linux, on ext4 and overlayfs. The standard implementation
uses fcntl after restoration by editing. Observed on Linux (`plainbase-rs-gate:r2`) with the flock mutation: the
independent fcntl, second-acquire, concurrent-duplicate and distinct-markers tests failed on overlayfs `/tmp` (child
HELD instead of REFUSED), and the JDK test failed on an ext4 named volume (the JVM probe was not refused).

## Content policy and read-only create gates

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalContentPolicyTest.kt | wildcard exclude prefixes do not prune unrelated traversal | `local_content_policy::tests::wildcard_exclude_prefixes_do_not_prune_unrelated_traversal` | Same patterns, paths and decisions from the policy fixture. |
| LocalContentPolicyTest.kt | file eligibility independently enforces configured and legacy ancestor exclusions | `local_content_policy::tests::file_eligibility_independently_enforces_configured_and_legacy_ancestor_exclusions` | Same configured excludes and legacy ignores on ancestor paths. |
| LocalContentPolicyTest.kt | literal subtree optimization prunes traversal without changing JDK file-match semantics | `local_content_policy::tests::literal_subtree_optimization_prunes_traversal_without_changing_jdk_file_match_semantics` | Same separate traversal/file decisions for secret and its child. |
| LocalContentPolicyTest.kt | a non-recursive include prunes child-directory traversal while retaining root files | `local_content_policy::tests::a_non_recursive_include_prunes_child_directory_traversal_while_retaining_root_files` | Same bounded include and paths. |
| LocalContentPolicyTest.kt | bounded includes keep JDK file matching and only their needed ancestors | `local_content_policy::tests::bounded_includes_keep_jdk_file_matching_and_only_their_needed_ancestors` | All eight configurations and all 36 file/traversal assertions. File expectations generated by BoundedOracle.java; malformed slash-in-class pattern still refuses. |
| LocalContentPolicyTest.kt | degenerate admitted globs retain their existing prefix semantics | `local_content_policy::tests::degenerate_admitted_globs_retain_their_existing_prefix_semantics` | Same repeated-slash and dot-slash patterns. |
| LocalContentPolicyTest.kt | hidden authorization requires the full literal prefix through the hidden segment | `local_content_policy::tests::hidden_authorization_requires_the_full_literal_prefix_through_the_hidden_segment` | Same explicit and wildcard hidden prefixes. |
| LocalContentPolicyTest.kt | the reserved directory is never content even when an include names it | `local_content_policy::tests::the_reserved_directory_is_never_content_even_when_an_include_names_it` | Same reserved and permitted dot directories. |
| LocalContentPolicyTest.kt | metadata follows folder reachability but honors an explicit sidecar exclusion | `local_content_policy::tests::metadata_follows_folder_reachability_but_honors_an_explicit_sidecar_exclusion` | Same reachable folder and sidecar exclusion. |
| LocalContentPolicyTest.kt | shared policy construction excludes a DATA_DIR nested under the local root | `local_content_policy::tests::shared_policy_construction_excludes_a_data_dir_nested_under_the_local_root` | Configuration cut takes registry, explicit main path and data directory instead of PlainbaseConfig; same decisions. |
| LocalContentPolicyTest.kt | shared policy construction maps an object primary to ALL | `local_content_policy::tests::shared_policy_construction_maps_an_object_primary_to_all` | Configuration cut takes explicit paths; same shared ALL instance. |
| LocalContentPolicyTest.kt | production policy and store exclude a physical DATA_DIR through a symlinked root | plainbase-testkit `local_content_policy_factory::production_policy_and_store_exclude_a_physical_data_dir_through_a_symlinked_root` | Ported over the production `content_policies` and `RootStoreFactory::local` with the same alias root, nested DATA_DIR, bytes, size hash and expected outcomes, including the asset write refused with a test edit grant. The configuration cut passes the main content root and data directory explicitly. Kotlin skips when a symlink cannot be created; this port requires one, as macOS and Linux both allow it. |
| nativeTest/LocalContentPolicyNativeTest.kt | jdk glob semantics are preserved for immediate and top-level files | `local_content_policy::tests::jdk_glob_semantics_are_preserved_for_immediate_and_top_level_files` | Same includes and three paths; cargo test executes native machine code. |
| nativeTest/LocalContentPolicyNativeTest.kt | bounded traversal keeps an eligible parent but prunes beyond the file boundary | `local_content_policy::tests::bounded_traversal_keeps_an_eligible_parent_but_prunes_beyond_the_file_boundary` | Same includes and six decisions. |
| CreateGatesTest.kt | resolveParent reports the existing prefix + missing tail without creating anything | `create_gates::tests::resolve_parent_reports_the_existing_prefix_missing_tail_without_creating_anything` | Same a/b/c/page.md tree, existing a, missing b/c, and no directory creation. |
| CreateGatesTest.kt | an unavailable root is deferred to the store root-loss classifier | `create_gates::tests::an_unavailable_root_is_deferred_to_the_store_root_loss_classifier` | Same absent-root gate result and absence after the call. |
| CreateGatesTest.kt | a rejected create with missing parents leaves no directories behind (the gates never mutate) | `local_content_store::write::tests::a_rejected_create_with_missing_parents_leaves_no_directories_behind_the_gates_never_mutate` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| CreateGatesTest.kt | a case alias of an excluded existing parent is rejected before mutation on case-insensitive filesystems | `local_content_store::write::tests::a_case_alias_of_an_excluded_existing_parent_is_rejected_before_mutation_on_case_insensitive_filesystems` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. The alias assertion runs only on a case-insensitive filesystem, as in the original test. |
| CreateGatesTest.kt | a parent segment occupied by a FILE reports occupiedByFile; end-to-end the create refuses with nothing written | `local_content_store::write::tests::a_parent_segment_occupied_by_a_file_reports_occupied_by_file_end_to_end_the_create_refuses_with_nothing_written` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| CreateGatesTest.kt | a bounded include rejects directory access beyond its root-file boundary | `local_content_store::write::tests::a_bounded_include_rejects_directory_access_beyond_its_root_file_boundary` | Ported with the same filesystem inputs and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. The refused `new/sub/page.md` create sends `# No` where Kotlin sends `# No\n`; the gate refuses before any byte is read, so the outcome is the same. |

The four store-driven CreateGates rows contain five createExclusive call sites and are now ported. No assigned Kotlin row is not applicable.
The thirteen LocalContentPolicy domain-ledger deferrals that can run without a store are discharged here, and their rows
in `ledger/domain/content.md` (and the reserved-directory row in `ledger/domain/discussion.md`) point to these tests; the
combined RootStoreFactory row is ported in plainbase-testkit.

Configuration glob errors remain LocalContentPolicyError::Glob until boot/offline configuration handling; IO errors
remain LocalContentPolicyError::Io. Kotlin ConfigDecoder validates globs before RootBootPreparation constructs the
policies. An unexpected construction failure propagates through RootBootPreparation into serve cleanup, while offline
admin/reindex catch and log boot failures. Directory iteration returns io::Error at open and per entry, so callers can
retain their best-effort or root-loss classification. The glob overload also retains a distinct construction error;
GitBundleDr cleanup callers must preserve the IO-only best-effort boundary.

Rust-only coverage: exact refusal strings, symlinked parent into a live in-root directory, NFC raw-parent reuse and
byte-order collision winners, excluded/ignored/non-content candidates, legal symlinked roots, ancestor DATA_DIR,
case aliases, bounded directory access, missing containment targets, glob directory filtering and typed IO errors,
empty includes, .git refusal, map order and explicit primary path, physical exclusions with absent tails and duplicates,
literal-prefix normalization, same-tree blankness, absent-root first bind, changed blank-tree loss, concurrent populated
rebind notification, followed file keys, ignored-entry blankness and read/execute-only traversal.
Undecodable names use the existing JVM replacement decoder consistently with scan and Kotlin's CreateGates:
parent resolution reuses the raw directory, sibling collision checks decode names, and effective paths decode
relative components before applying policy. `effective_paths_use_the_jvm_replacement_spelling_for_undecodable_components`
first failed with None instead of the replacement TreePath on macOS. The Linux-only
`undecodable_parent_names_are_reused_with_the_jvm_replacement_spelling` and
`creates_reuse_undecodable_raw_parents_before_and_after_scan_without_a_replacement_twin` pin raw parent reuse
without creating a separate replacement-character directory. APFS refuses such names at creation, so the actual
invalid-byte fixture is Linux-only and awaits the coordinator gate. NFC collision
winner assertions with both forms run only when the volume permits both raw spellings. The case-alias assertion runs
only on case-insensitive volumes. Real mid-walk unmount/permission revocation and a symlink swap timed between stat
and canonicalization were not induced; the code retains per-entry IO errors and fail-closed canonical containment.

`value_based_root_key_comparison_announces_an_extra_rebind_after_an_aba_flip` pins three successful value-based
comparisons: A to B, B to A, then an older A capture to B. Unlike Kotlin's reference CAS, Rust may announce an extra
rebind after this flip. The extra observation revocation fails closed and does not authorize deletion.
`blankness_requires_positive_end_of_directory_even_after_an_entry_fault` pins empty, populated and failed-entry
iterators. Rust already treats an entry error as not blank. Kotlin catches IOException at directory open, but an
iteration fault escapes as DirectoryIteratorException; retaining Rust's non-blank decision avoids treating failed
enumeration as evidence of emptiness. This is a Kotlin correction for the coordinator's kotlin-fixes ledger.
`broken_cwd_normalization_errors_reach_policy_and_store_callers` re-executes in a disposable child cwd, removes it,
and asserts three cases: empty input is InvalidInput, relative input is NotFound, and an absolute path still works.
Both LocalContentPolicyError::Io and LocalContentStore's io::Error preserve the failures for boot callers.

Validation mutation: filtering out the symlink-ancestor rejection let alias/page.md pass through an in-root directory
link. `create_gates::tests::symlinked_parent_is_rejected_even_when_it_points_inside_the_root` went red with actual None
and the exact symlink rejection expected. Restored by editing; the same test then passed.

## Local content reads and scans

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalContentStoreTest.kt | scanning demo-docs finds exactly the committed .md set plus the asset and sidecar | `local_content_store::read_tests::scanning_demo_docs_finds_exactly_the_committed_md_set_plus_the_asset_and_sidecar` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | dot-prefixed entries and .git directories are excluded from the scan | `local_content_store::read_tests::dot_prefixed_entries_and_git_directories_are_excluded_from_the_scan` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a nested DATA_DIR is excluded from the scan: app-owned databases are never indexed or served | `local_content_store::read_tests::a_nested_data_dir_is_excluded_from_the_scan_app_owned_databases_are_never_indexed_or_served` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a nested DATA_DIR subdirectory is excluded from the scan | `local_content_store::read_tests::a_nested_data_dir_subdirectory_is_excluded_from_the_scan` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a DATA_DIR spelled through a root alias is excluded from a physical root | `local_content_store::write::tests::a_data_dir_spelled_through_a_root_alias_is_excluded_from_a_physical_root` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | a prospective DATA_DIR through an alias is excluded before it exists | `local_content_store::write::tests::a_prospective_data_dir_through_an_alias_is_excluded_before_it_exists` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | content.ignore globs exclude matching paths | `local_content_store::read_tests::content_ignore_globs_exclude_matching_paths` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | configured membership scans admitted pages and assets without opening nested hidden paths | `local_content_store::read_tests::configured_membership_scans_admitted_pages_and_assets_without_opening_nested_hidden_paths` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | bounded configured membership scans and lists only admitted subtrees | `local_content_store::read_tests::bounded_configured_membership_scans_and_lists_only_admitted_subtrees` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | configured membership rejects a prospective create before making parents | `local_content_store::write::tests::configured_membership_rejects_a_prospective_create_before_making_parents` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | asset writes reject configured excludes and paths outside includes without changing existing parents | `local_content_store::write::tests::asset_writes_reject_configured_excludes_and_paths_outside_includes_without_changing_existing_parents` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | a post-scan in-root ancestor symlink cannot redirect reads stats or CAS into an excluded path | `local_content_store::write::tests::a_post_scan_in_root_ancestor_symlink_cannot_redirect_reads_stats_or_cas_into_an_excluded_path` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | an NFD-named file scans to an NFC TreePath and reads back via the retained raw name | `local_content_store::read_tests::an_nfd_named_file_scans_to_an_nfc_tree_path_and_reads_back_via_the_retained_raw_name` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a file whose name contains a legal control char (tab) scans without throwing the rebuild | `local_content_store::read_tests::a_file_whose_name_contains_a_legal_control_char_tab_scans_without_throwing_the_rebuild` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | NFD and NFC byte-forms colliding: byte-order winner indexed, content served, issue recorded | `local_content_store::read_tests::nfd_and_nfc_byte_forms_colliding_byte_order_winner_indexed_content_served_issue_recorded` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | RawByteOrder compares filename bytes as UNSIGNED - the B3/A4 winner rule | `local_content_store::read_tests::raw_byte_order_compares_filename_bytes_as_unsigned_the_b3_a4_winner_rule` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | the guides _folder.yaml yields (title=Guides, order=1, slug=null) | `local_content_store::read_tests::the_guides_folder_yaml_yields_title_guides_order_1_slug_null` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a runtime _folder.yaml with a slug parses and round-trips | `local_content_store::read_tests::a_runtime_folder_yaml_with_a_slug_parses_and_round_trips` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | configured exclusions suppress folder metadata while admitted metadata still loads | `local_content_store::read_tests::configured_exclusions_suppress_folder_metadata_while_admitted_metadata_still_loads` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | authoritative local roots reject unconditional write before mutation | `local_content_store::write::tests::authoritative_local_roots_reject_unconditional_write_before_mutation` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | mirror write then read round-trips, creating parent directories | `local_content_store::write::tests::mirror_write_then_read_round_trips_creating_parent_directories` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | writing via the NFC TreePath overwrites the indexed NFD-named file, not a new sibling | `local_content_store::write::tests::writing_via_the_nfc_tree_path_overwrites_the_indexed_nfd_named_file_not_a_new_sibling` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | a file under an NFD-named directory reads back via the NFC TreePath | `local_content_store::read_tests::a_file_under_an_nfd_named_directory_reads_back_via_the_nfc_tree_path` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a non-UTF-8 _folder.yaml is tolerated: scan completes and the folder meta is null | `local_content_store::read_tests::a_non_utf_8_folder_yaml_is_tolerated_scan_completes_and_the_folder_meta_is_null` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a symlink is skipped (not followed) by the scan | `local_content_store::read_tests::a_symlink_is_skipped_not_followed_by_the_scan` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | list returns the immediate children of a directory (folders then files) | `local_content_store::read_tests::list_returns_the_immediate_children_of_a_directory_folders_then_files` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | list resolves an NFC/NFD collision the same way scan does (winner only, no issue surfaced) | `local_content_store::read_tests::list_resolves_an_nfc_nfd_collision_the_same_way_scan_does_winner_only_no_issue_surfaced` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | stat reports directory, regular-file size, and null for an unindexed path | `local_content_store::read_tests::stat_reports_directory_regular_file_size_and_null_for_an_unindexed_path` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | stat requires scan membership for in-root symlinks metadata and post-scan files | `local_content_store::read_tests::stat_requires_scan_membership_for_in_root_symlinks_metadata_and_post_scan_files` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | read/stat/list on a gitignored .git path return null/empty (never the on-disk bytes) | `local_content_store::read_tests::read_stat_list_on_a_gitignored_git_path_return_null_empty_never_the_on_disk_bytes` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | read/stat/list on a .obsidian dir and a dotfile return null/empty | `local_content_store::read_tests::read_stat_list_on_a_obsidian_dir_and_a_dotfile_return_null_empty` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | read of a symlink pointing OUT of root returns null, not the target bytes | `local_content_store::read_tests::read_of_a_symlink_pointing_out_of_root_returns_null_not_the_target_bytes` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | read through a DIRECTORY symlink (evil -> outside) returns null | `local_content_store::read_tests::read_through_a_directory_symlink_evil_outside_returns_null` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | stat of an INDEXED entry replaced post-scan by a dangling or escaping symlink returns null | `local_content_store::read_tests::stat_of_an_indexed_entry_replaced_post_scan_by_a_dangling_or_escaping_symlink_returns_null` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | stat of an INDEXED entry deleted post-scan returns null (merely missing, no symlink) | `local_content_store::read_tests::stat_of_an_indexed_entry_deleted_post_scan_returns_null_merely_missing_no_symlink` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | a symlinked _folder.yaml is not followed: folder meta is null, no out-of-root content read | `local_content_store::read_tests::a_symlinked_folder_yaml_is_not_followed_folder_meta_is_null_no_out_of_root_content_read` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreTest.kt | createExclusive AND writeAssetExclusive reject a symlinked ancestor; nothing is written through the link | `local_content_store::write::tests::create_exclusive_and_write_asset_exclusive_reject_a_symlinked_ancestor_nothing_is_written_through_the_link` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | createExclusive never exposes the target as a 0-byte file (the no-empty-window invariant) | `local_content_store::write::tests::create_exclusive_never_exposes_the_target_as_a_0_byte_file_the_no_empty_window_invariant` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | writeAssetExclusive into a symlinked content ROOT succeeds (parent check follows links) | `local_content_store::write::tests::write_asset_exclusive_into_a_symlinked_content_root_succeeds_parent_check_follows_links` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | writeAssetExclusive into a child of a regular-FILE parent is ParentMissing, not Rejected; nothing written | `local_content_store::write::tests::write_asset_exclusive_into_a_child_of_a_regular_file_parent_is_parent_missing_not_rejected_nothing_written` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | createExclusive rejects exactly the segment names scan skips (_folder.yaml, dotfile, ignore glob) | `local_content_store::write::tests::create_exclusive_rejects_exactly_the_segment_names_scan_skips_folder_yaml_dotfile_ignore_glob` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | a DATA_DIR that is a strict ANCESTOR of root does not block creates (effective-exclusion parity) | `local_content_store::write::tests::a_data_dir_that_is_a_strict_ancestor_of_root_does_not_block_creates_effective_exclusion_parity` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | alias-equivalent and physical ancestor exclusions remain no-ops | `local_content_store::write::tests::alias_equivalent_and_physical_ancestor_exclusions_remain_no_ops` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreTest.kt | a DATA_DIR strictly INSIDE root still rejects a create targeting under it (no over-correction) | `local_content_store::write::tests::a_data_dir_strictly_inside_root_still_rejects_a_create_targeting_under_it_no_over_correction` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreRootLossNativeTest.kt | a read that THROWS on a GONE root is RootDown, and the store MARKS on the way out | `local_content_store::read_tests::a_read_that_throws_on_a_gone_root_is_root_down_and_the_store_marks_on_the_way_out` | Ported, real permission failure; skips as uid 0 because root bypasses permission bits. |
| LocalContentStoreRootLossNativeTest.kt | a read that THROWS on a LIVE root RETHROWS the genuine fault - never a false root_unavailable | `local_content_store::read_tests::a_read_that_throws_on_a_live_root_rethrows_the_genuine_fault_never_a_false_root_unavailable` | Ported, real permission failure; skips as uid 0 because root bypasses permission bits. |
| LocalContentStoreRootLossNativeTest.kt | a page DELETED under a LIVE root is NoBytes - and that is the WHOLE of what a store may say (C1) | `local_content_store::read_tests::a_page_deleted_under_a_live_root_is_no_bytes_and_that_is_the_whole_of_what_a_store_may_say_c1` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreRootLossNativeTest.kt | CAS Deleted on a gone root is RootUnavailable - NEVER 409 page_deleted | `local_content_store::write::tests::cas_deleted_on_a_gone_root_is_root_unavailable_never_409_page_deleted` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreRootLossNativeTest.kt | CAS Unreadable on a gone root is RootUnavailable - NEVER 503 content_unreadable | `local_content_store::write::tests::cas_unreadable_on_a_gone_root_is_root_unavailable_never_503_content_unreadable` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. The permission assertion skips uid 0, which bypasses POSIX mode bits. |
| LocalContentStoreRootLossNativeTest.kt | a CLEANUP throw on a GONE root is classified - the classifier sits at the frame's EXIT, not at its outcomes | `local_content_store::write::tests::a_cleanup_throw_on_a_gone_root_is_classified_the_classifier_sits_at_the_frames_exit_not_at_its_outcomes` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. The permission assertion skips uid 0, which bypasses POSIX mode bits. |
| LocalContentStoreRootLossNativeTest.kt | a CLEANUP throw on a LIVE root still escapes as today's raw fault - and that is deliberate | `local_content_store::write::tests::a_cleanup_throw_on_a_live_root_still_escapes_as_todays_raw_fault_and_that_is_deliberate` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. The permission assertion skips uid 0, which bypasses POSIX mode bits. |
| LocalContentStoreRootLossNativeTest.kt | createExclusive into a gone root is RootUnavailable, and the root is NOT recreated | `local_content_store::write::tests::create_exclusive_into_a_gone_root_is_root_unavailable_and_the_root_is_not_recreated` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. `create_through_a_dangling_root_symlink_is_root_unavailable_even_after_a_live_preflight` also pins two dangling-root cases. Before the fix the exit-reprobe case returned Rejected rather than typed RootUnavailable. The gate now defers a root canonicalization failure to the store. Kotlin has this defect: a dangling symlink counts as an existing outside-root ancestor, so create returns Rejected (400) instead of the documented root_unavailable (503). The Rust test proves the typed 503 contract; HTTP route execution remains unported. |
| LocalContentStoreRootLossNativeTest.kt | writeAssetExclusive into a gone root is RootUnavailable - NEVER 404 PageMissing | `local_content_store::write::tests::write_asset_exclusive_into_a_gone_root_is_root_unavailable_never_404_page_missing` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreRootLossNativeTest.kt | an UNMOUNTED root is GONE, not empty - a different tree at the same path is never AVAILABLE | `local_content_store::read_tests::an_unmounted_root_is_gone_not_empty_a_different_tree_at_the_same_path_is_never_available` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreRootLossNativeTest.kt | a read through an UNMOUNTED root is RootDown, and the store MARKS it - never the 404 that says the page is gone | `local_content_store::read_tests::a_read_through_an_unmounted_root_is_root_down_and_the_store_marks_it_never_the_404_that_says_the_page_is_gone` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreRootLossNativeTest.kt | a write into an UNMOUNTED root is refused - the page is never written to the mount point underneath | `local_content_store::write::tests::a_write_into_an_unmounted_root_is_refused_the_page_is_never_written_to_the_mount_point_underneath` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreRootLossNativeTest.kt | a REPLACED tree WITH CONTENT is a DEPLOY, not a loss - the probe rebinds and the root keeps serving | `local_content_store::read_tests::a_replaced_tree_with_content_is_a_deploy_not_a_loss_the_probe_rebinds_and_the_root_keeps_serving` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreRootLossNativeTest.kt | the rebind STICKS - the redeployed tree can then be emptied in place, and that is a live empty root, not a loss | `local_content_store::read_tests::the_rebind_sticks_the_redeployed_tree_can_then_be_emptied_in_place_and_that_is_a_live_empty_root_not_a_loss` | Ported, same filesystem inputs and assertions; NFC/NFD cases detect the actual filesystem regime. |
| LocalContentStoreRootLossNativeTest.kt | a READ-ONLY root is NOT root loss - reads still serve, and a write is content_unreadable, never marked | `local_content_store::write::tests::a_read_only_root_is_not_root_loss_reads_still_serve_and_a_write_is_content_unreadable_never_marked` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. The permission assertion skips uid 0, which bypasses POSIX mode bits. |
| LocalContentStoreRootLossNativeTest.kt | a healthy write is untouched by the classifier - the ordinary path passes through byte-unchanged | `local_content_store::write::tests::a_healthy_write_is_untouched_by_the_classifier_the_ordinary_path_passes_through_byte_unchanged` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreConcurrencyTest.kt | readers racing concurrent rescans always see a complete old-or-new snapshot | `local_content_store::read_tests::readers_racing_concurrent_rescans_always_see_a_complete_old_or_new_snapshot` | Ported: 40 base pages, 40 extra pages, four concurrent readers, six alternating rescans; list sizes are exactly 40 or 80, the anchor remains readable and stat-able, no reader failures, and a positive read count. |
| LocalContentStorePolicyNativeTest.kt | physical DATA_DIR is excluded through a symlinked content root | `local_content_store::write::tests::physical_data_dir_is_excluded_through_a_symlinked_content_root` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStorePolicyNativeTest.kt | in-root ancestor symlink cannot redirect indexed reads stats or CAS | `local_content_store::write::tests::in_root_ancestor_symlink_cannot_redirect_indexed_reads_stats_or_cas` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |

`LocalContentStore` implements the complete `ContentStore` port, including watch delegation and guarded writes.
`the_content_store_trait_delegates_reads_and_guarded_mutations` executes the port methods.
Constructors also carry write atomics and the root name.
`with_probe_root` accepts a fallible probe for composition that must propagate identity-publication failures;
`with_fallible_identity_rebind` binds `fallible_root_liveness_probe`, and `with_on_identity_rebind` wraps it with a callback that cannot fail (see "Fallible identity rebind" at the end). The callbacks are never printed by Debug.

Errors stay `RootStoreError::Io` until the caller's root-loss guard or catch-all. `scan` and folder-sidecar IO
propagate to `IndexSourceReader.read`'s per-root catch (through its private `scan`) and to
`AdoptionPass.scan` under `RootLossClassifier.guarding`. `read_classified` converts only a NotFound race to
NoBytes and only IO/NoBytes on a downed root to RootDown, after publishing the loss. Other read IO reaches
`AbsenceClassifier.read` unchanged, then the caller's type-specific guard or outer catch. `stat` intentionally
consumes IO as None. The write methods now preserve the typed Unreadable outcomes described below.

Snapshot publication uses a short poison-recovering RwLock around an Arc, retaining one snapshot per operation.
Scan grouping and snapshot maps preserve discovery insertion order; lists partition folders before files.
Collision comparison calls the existing unsigned UTF-8 RawByteOrder without allocating comparison keys.
Raw directory/file names resolve NFC addresses and Git staging paths; newly discovered decomposed parents retain
the existing NFC fallback until a rescan. Sidecar UTF-8 decoding stays strict and malformed bytes suppress metadata.
Non-UTF-8 filenames keep the JVM replacement spelling through the existing decoder; APFS rejects the invalid-name
fixture before enumeration, so its filesystem assertions run on Linux. The decode assertion runs on both hosts.
All write IO sites use path_io_error, retaining the failing path and ErrorKind. PermissionDenied and NotFound
messages use the JDK's path-only form. Other errors retain the host Rust IO description after the path;
exact JDK errno wording and two-path move exception formatting are not reproduced.
Where the texts reach: no REST or MCP body carries them (the write routes answer fixed messages). A CAS
Unreadable cause reaches the adopt CLI line ("could not be written: <cause>") and the proposal-apply error log; a
raw live-root IO fault reaches the 500 handler's log. A temp-file creation failure names the parent directory
(tempfile adds `at path "<temp>"` for other kinds) where the JDK named only the temp file, whose random digits
made that text unstable; a target-path failure keeps the JDK's `<path>: <strerror>` shape plus Rust's
` (os error N)` suffix.

Recorded deviation, temp-file name length. Kotlin names write temps `Files.createTempFile(parent, ".<leaf>.", ".tmp")`
(CAS, reserve-then-move and writeMirror), and the JDK puts an unsigned random long of up to 20 digits between prefix
and suffix; `tempfile` uses 6 random characters. For a leaf of about 230 to 243 bytes the JDK temp name can exceed
NAME_MAX (a JVM oracle on macOS failed 88/200 at 230 bytes and 200/200 from 236 to 243), so Kotlin's CAS on such a page
returns Unreadable (REST 503 `content_unreadable`, adopt "could not be written") and its no-hardlink create fallback
refuses, while Rust writes the page. Both fail from 244 bytes. The Rust outcome is kept: a legal filename the create
path already accepts stays editable. Recorded as a Kotlin defect in `kotlin-fixes.md`.

Rust-only tests pin raw collision winners independently of filesystem normalization, snapshot publication and
rescan membership, failed-scan snapshot retention, raw repository/target resolution, no probe for successful reads,
loss-publication ordering, fallible callback error retention and undecodable filename behavior. Frozen input trees
(64 rows), collision names (2 rows), and an invalid filename (1 row) are loaded from `tests/fixtures/store-read/`.
Existing repository demo-docs are read in place. No generated oracle data is introduced.

The additional deterministic listed-child deletion test pins `complete = false` without filesystem timing: the
file policy deletes the other already-enumerated child after the first stat. The remaining readable file is published.
The required reverse-collision mutation made `collision_resolution_picks_the_raw_name_winner_on_every_filesystem`
fail with NFC `réunion.md` instead of decomposed `re\u{301}union.md`; the comparator was restored by editing.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| LocalContentStoreCasTest.kt | an external write between the CAS read and the rename is caught | `local_content_store::write::tests::an_external_write_between_the_cas_read_and_the_rename_is_caught` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreCasTest.kt | a matching base_hash with no concurrent write completes the rename | `local_content_store::write::tests::a_matching_base_hash_with_no_concurrent_write_completes_the_rename` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreCasTest.kt | a stale base_hash is rejected as a Mismatch with the on-disk state | `local_content_store::write::tests::a_stale_base_hash_is_rejected_as_a_mismatch_with_the_on_disk_state` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. |
| LocalContentStoreCasTest.kt | a pre-rename I/O failure yields Unreadable, not an escaping exception, and the file is intact | `local_content_store::write::tests::a_pre_rename_i_o_failure_yields_unreadable_not_an_escaping_exception_and_the_file_is_intact` | Ported with the same filesystem inputs, payload bytes and expected outcomes; fixture payloads are loaded from store-write/bytes.tsv. The permission assertion skips uid 0, which bypasses POSIX mode bits. |

The write port completes 45 Kotlin rows: CreateGatesTest 4 (five store calls), LocalContentStoreTest 16,
LocalContentStoreCasTest 4, LocalContentStoreExoticFsTest 10, LocalContentStorePolicyNativeTest 2,
and LocalContentStoreRootLossNativeTest 9. None of these is deferred or not applicable.
LocalContentStoreConcurrencyTest's sole row is already ported in read_tests, unchanged; it has no write calls.
LocalContentPolicyTest's factory integration is ported in plainbase-testkit over RootStoreFactory. The two domain/service.md
CitationFactory deferrals for LocalContentStoreCasTest are discharged by the matching-base and stale-base tests
listed above, using the real CitationFactory. The domain ledger rows that were deferred on these writes now name
the tests above: six LocalContentStoreRootLossNativeTest rows and the two CitationFactory rows in
`domain/service.md`, and three LocalContentStoreTest alias rows in `domain/content.md`.

Only LocalContentStore.kt is assigned production source: write, write_mirror, compare_and_swap_write,
create_exclusive and write_asset_exclusive return Result with RootStoreError. with_atomics injects FileAtomics;
with_root_name selects the root carried by Unavailable. Temp writes use tempfile with mode 0600 and explicit
cleanup and a checked close before publication; hardlinks publish full bytes exclusively. Only page creates have the exclusive-reservation fallback;
asset writes fail closed. The fallback's empty-file window is intentional and tested. CAS rechecks device/inode
and nanosecond mtime, and marks copy failure as target_mutated. The shared gates and retained raw names preserve
symlink, exclusion, NFC parent and leaf rules. The exit classifier wraps body and cleanup IO, publishes loss
before returning Unavailable, preserves non-IO failures and never calls a readable read-only root down.

Catch-site trace: WritePipeline.write catches RootUnavailable at the store CAS call and restores the prior dirty
mark before rethrowing; WritePipeline.create catches it at exclusive create and clears the fresh mark before
rethrowing. Their typed Unreadable arms retain or undo intent according to target_mutated. Cleanup IO on a live
root remains an escaping Io, through GuardedMutatingFacade and RouteSupport.guarded to KtorServer's
StatusPages exception<Throwable> handler, which answers the internal-error envelope. RootUnavailable is
caught separately by RouteSupport.guarded. Asset-store errors likewise propagate through
GuardedMutatingFacade.writeAsset and PageWriteRoutes to those handlers. Mirror writes reach
`ObjectContentStore`'s mirror-write helper, which retries ordinary errors once. A second failure reaches hydrate's strict refusal or warm-boot invalidation.
The unconditional local write refusal is Other, preserving the
programming-error path. No conversion to a generic service Internal occurs in this adapter.

Six other Rust-only tests pin existing-target byte preservation, a raced fallback reservation, fresh decomposed
parents and unseen equivalent leaves, private file mode with a 255-byte asset name, and publication failure /
success probe counts, and the generic-link-IO distinction from filesystem/unsupported-operation fallback.
Frozen fixture payloads (51 TSV rows, newline and one-byte escapes), reserved segments
(3 lines), and the original 8203-byte atomic-create body live under tests/fixtures/store-write and are loaded
with include_str; their sizes/counts are asserted. These are transcribed test inputs, not JVM-oracle outputs.

Mutation: temporarily replace the existing target in create_exclusive instead of returning Exists. The real
creating_an_existing_target_preserves_its_bytes test went red: Created { new_hash: "13" } versus Exists(page.md).
The mutation was removed by editing before final gates. Linux compilation/runtime validation belongs to the
coordinator; the local gate runs on macOS. Permission tests skip uid 0 only, as in the Kotlin tests.

## File watcher

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| FileWatcherTest.kt | .git churn and the excluded nested DATA_DIR never reach the callback; content events do; the exclusion warns | `file_watcher::tests::git_churn_and_the_excluded_nested_data_dir_never_reach_the_callback_content_events_do_the_exclusion_warns` | Same seed directories, five blob writes, config/state/theme writes and positive docs/sentinel.md control. Native two-path barrier drains the stream before negative assertions; construction asserts exactly one WARN containing data, as Kotlin does. |
| FileWatcherTest.kt | watch registration skips a nested DATA_DIR subdirectory | `file_watcher::tests::watch_registration_skips_a_nested_data_dir_subdirectory` | Same data/themes and docs/page.md seed. Checks subtree filtering with a positive content control on both native backends; the Linux registration walk has separate tests. FSEvents has one recursive registration. |
| FileWatcherTest.kt | watch registration excludes a nested DATA_DIR spelled through a root alias | `file_watcher::tests::watch_registration_excludes_a_nested_data_dir_spelled_through_a_root_alias` | Same real root, alias, state and docs. Checks filtered state writes and delivered docs control on both platforms. FSEvents has no per-directory registrations to enumerate. |
| FileWatcherTest.kt | a directory created after watch start is registered on sight: a later edit inside it is seen | `watch_backend::linux::tests::a_directory_created_after_watch_start_is_registered_on_sight_a_later_edit_inside_it_is_seen` | Same seed.md, newdir/nested.md creation, directory callback before subsequent edit, and nested callback assertion; enumerates the actual inotify registrations. Linux only. |
| FileWatcherTest.kt | configured traversal watches admitted directories and ignores excluded churn | `watch_backend::linux::tests::configured_traversal_watches_admitted_directories_and_ignores_excluded_churn` | Same includes, excludes, seed files, writes, metadata change and directory deletion. Asserts all four actual registrations, positive callbacks and absence of excluded callbacks after the native drain fence. Linux only. |
| FileWatcherTest.kt | bounded wildcard registration keeps only the root and admitted subtrees | `watch_backend::linux::tests::bounded_wildcard_registration_keeps_only_the_root_and_admitted_subtrees` | Same includes and seed tree, actual root/.crew/docs registrations and README.md/docs/page.md edit callbacks. Linux only. |
| FileWatcherTest.kt | bounded wildcard registers new depth-one directories but not depth-two directories | `watch_backend::linux::tests::bounded_wildcard_registers_new_depth_one_directories_but_not_depth_two_directories` | The real inotify watcher registers only root and a at startup. The a edit adds no effective kernel watch, and atomically moving in b adds one by the time its callback is observed, with the map ending at root/a/b. Each native count comes from the inotify fdinfo entries. Linux reuses a descriptor for repeated adds on the same inode. |
| FileWatcherTest.kt | a legacy ignore glob matching the empty relative path does not skip the root registration | `watch_backend::linux::tests::a_legacy_ignore_glob_matching_the_empty_relative_path_does_not_skip_the_root_registration` | Registration half: same ignored directory and * glob, actual registration set is exactly the root and directory_count is 1. The callback-filter half in file_watcher::tests now runs on both platforms. Registration enumeration is Linux only. |
| FileWatcherTest.kt | an ANCESTOR DATA_DIR (CONTENT_DIR nested inside it) never excludes the tree: the watcher still fires | `file_watcher::tests::an_ancestor_data_dir_content_dir_nested_inside_it_never_excludes_the_tree_the_watcher_still_fires` | Same content/page.md seed, ancestor exclusion and content/touched.md write, with real event delivery. |
| FileWatcherTest.kt | registration-failure classification: a vanished directory stays quiet; anything else WARNs the consequence | `file_watcher::tests::registration_failure_classification_a_vanished_directory_stays_quiet_anything_else_warns_the_consequence` and `registration_and_exclusion_warning_text_keeps_the_operator_consequence` | Same vanished and huge-tree/sub inputs and refusal text; the second test captures the single warning and operator consequence. |
| FileWatcherTest.kt | a cancelled key over a DELETED directory is no gap; one over a directory STILL STANDING is (C2) | `file_watcher::tests::a_cancelled_key_over_a_deleted_directory_is_no_gap_one_over_a_directory_still_standing_is_c2` | Same deleted-subdir, still-here and unknown key cases. |
| FileWatcherTest.kt | an unexpected liveness-probe failure breaks the epoch before reporting the watcher dead | `file_watcher::tests::an_unexpected_liveness_probe_failure_breaks_the_epoch_before_reporting_the_watcher_dead` | Same 10ms heartbeat, probe failed message and break-before-failure ordering. The input returns a typed error; Rust panic containment is tested separately. |
| FileWatcherTest.kt | a root deleted before registration is reported lost instead of crashing watcher construction | `file_watcher::tests::a_root_deleted_before_registration_is_reported_lost_instead_of_crashing_watcher_construction` | Same absent already-gone path, false liveness probe and 10ms heartbeat; uses each platform's native backend. |
| FileWatcherTest.kt | should close the raw WatchService when real partial registration coverage callback fails | not applicable | JDK WatchService registration seam. Rust-only `failed_initial_coverage_callback_closes_the_backend` checks typed callback failure cleanup. |
| FileWatcherTest.kt | W2: a service-close failure still joins the real callback worker and preserves the original failure | not applicable | JDK service wrapper and throwable identity seam. Rust close retains its capability error and joins after close failure; held-callback invariant covered by `close_joins_a_held_callback_and_repeated_close_waits_for_completion`. |
| FileWatcherTest.kt | W2: a callback held beyond the old 10s join keeps real close pending | not applicable | JDK worker/wrapper seam. Rust-only `close_joins_a_held_callback_and_repeated_close_waits_for_completion` asserts both closers remain pending until the callback is released, without a 10s test sleep. |
| ObservationBreakNativeTest.kt | a tree swapped at the same path ALWAYS breaks the epoch - the probe and the watcher cover each other | `local_content_store::watch_tests::a_tree_swapped_at_the_same_path_always_breaks_the_epoch_the_probe_and_the_watcher_cover_each_other` | Same page.md, removal/recreation and decoy.md; the production store watch wires both detectors. Both detectors disabled made this test fail after 20s; restoring them passed. On macOS, disabling either detector alone (the probe's rebind callback, or the watcher's root key cancellation branch) leaves it green, so it pins the property rather than one mechanism. |
| ObservationBreakNativeTest.kt | watch coverage is reported BEFORE the worker starts, so no report of its can be raced by a stale one | `file_watcher::tests::watch_coverage_is_reported_before_the_worker_starts_so_no_report_of_its_can_be_raced_by_a_stale_one` and `initial_coverage_precedes_native_worker_creation` | The Linux permission test retains the locked directory, Partial and CoverageLost assertions and skips root with a reason. Its /proc/self/task/*/comm check is only supplemental: the worker names itself after starting, so that check is racy. `initial_coverage_precedes_native_worker_creation` is the deterministic pin: it re-executes alone, compares native thread counts during coverage with the preconstruction baseline, and positively observes one added worker after a barrier. macOS enumerates Mach threads using ps -M; Linux enumerates /proc/self/task. Moving coverage publication after spawn failed on macOS with 3 threads versus the expected 2; restoring it passed. Coordinator Docker gates also ran as root and non-root, including the red steps. |
| acceptance/Phase2AcceptanceTest.kt | criterion 7: a file edited on disk outside Plainbase is searchable within 5 s (watcher, Linux only) | deferred | `conformance::phase2_acceptance::criterion_7_a_file_edited_on_disk_outside_plainbase_is_searchable_within_5_s_watcher_linux_only` edits a disposable demo fixture after the live watcher starts, then polls the composed search route for the sentinel within five seconds. Linux execution and closure belong to the coordinator. |
| RootLossWatcherNativeTest.kt | an IDLE root RENAMED away is marked - the shape that raises no event at all, on any platform | `local_content_store::watch_tests::an_idle_root_renamed_away_is_marked_the_shape_that_raises_no_event_at_all_on_any_platform` | Ported with the same filesystem transitions and store probe/mark/converge closures, shortening only the heartbeat to 200ms. Real native backend, exactly-once marks, explicit join. The Rust backends report a renamed or deleted root as a root key event (an FSEvents root change under the conventions' break mapping; inotify MOVE_SELF or DELETE_SELF on the root, a recorded deviation below), which runs the same probe/mark/converge path: with the liveness tick's `root_lost` call disabled these ports stayed green on macOS and in the Linux gate image as root. Tick-only detection is pinned by `file_watcher::tests::a_root_deleted_before_registration_is_reported_lost_instead_of_crashing_watcher_construction`, `a_regular_file_root_constructs_and_its_first_probe_publishes_only_root_lost` and `event_traffic_does_not_postpone_liveness_probes`, which went red under that probe on macOS. |
| RootLossWatcherNativeTest.kt | an IDLE root DELETED out from under the watcher is marked too - the other shape, and it must not need a rebuild | `local_content_store::watch_tests::an_idle_root_deleted_out_from_under_the_watcher_is_marked_too_the_other_shape_and_it_must_not_need_a_rebuild` | Ported with the same filesystem transitions and store probe/mark/converge closures, shortening only the heartbeat to 200ms. Real native backend, exactly-once marks, explicit join. The Rust backends report a renamed or deleted root as a root key event (an FSEvents root change under the conventions' break mapping; inotify MOVE_SELF or DELETE_SELF on the root, a recorded deviation below), which runs the same probe/mark/converge path: with the liveness tick's `root_lost` call disabled these ports stayed green on macOS and in the Linux gate image as root. Tick-only detection is pinned by `file_watcher::tests::a_root_deleted_before_registration_is_reported_lost_instead_of_crashing_watcher_construction`, `a_regular_file_root_constructs_and_its_first_probe_publishes_only_root_lost` and `event_traffic_does_not_postpone_liveness_probes`, which went red under that probe on macOS. |
| RootLossWatcherNativeTest.kt | an UNMOUNTED root is MARKED, not treated as a root that was REPLACED and re-registered | `local_content_store::watch_tests::an_unmounted_root_is_marked_not_treated_as_a_root_that_was_replaced_and_re_registered` | A real watcher probes every 200 ms after the original tree is renamed away and an empty mount point is created. The store's identity probe misses, the watcher marks the root once, and the breaks include RootLost and exclude WatchKeyCancelled. The extra Rust-only test `an_injected_unmount_flag_marks_root_loss_without_re_registration` feeds the translated platform unmount flag to a queued backend and checks that it drives one mark, emits only RootLost, and leaves the refresh count at one. |
| RootLossWatcherNativeTest.kt | the watch loop does not wedge when its last key dies - the liveness tick is what wakes it | `local_content_store::watch_tests::the_watch_loop_does_not_wedge_when_its_last_key_dies_the_liveness_tick_is_what_wakes_it` | Ported with the same filesystem transitions and store probe/mark/converge closures, shortening only the heartbeat to 200ms. Real native backend; it waits for the loss signal, then closes the already-exited worker cleanly, as Kotlin does (the mark stands in for Kotlin's latch). The Rust backends report a renamed or deleted root as a root key event (an FSEvents root change under the conventions' break mapping; inotify MOVE_SELF or DELETE_SELF on the root, a recorded deviation below), which runs the same probe/mark/converge path: with the liveness tick's `root_lost` call disabled these ports stayed green on macOS and in the Linux gate image as root. Tick-only detection is pinned by `file_watcher::tests::a_root_deleted_before_registration_is_reported_lost_instead_of_crashing_watcher_construction`, `a_regular_file_root_constructs_and_its_first_probe_publishes_only_root_lost` and `event_traffic_does_not_postpone_liveness_probes`, which went red under that probe on macOS. |
| RootLossWatcherNativeTest.kt | a LIVE root is never marked - the tick must not cry wolf on a tree that is simply quiet | `local_content_store::watch_tests::a_live_root_is_never_marked_the_tick_must_not_cry_wolf_on_a_tree_that_is_simply_quiet` | The negative control: the same quiet live root and one-second hold through the store's probe/mark/converge closures, with the heartbeat shortened to 200ms so several ticks probe the live root, then no mark. Real native backend, explicit join. |
| MultiWatcherNativeTest.kt | events from BOTH roots reach the one scheduler-shaped sink, each tagged with its own root | `local_content_store::watch_tests::events_from_both_roots_reach_the_one_scheduler_shaped_sink_each_tagged_with_its_own_root` | Same filesystem inputs and callback assertions through LocalContentStore.watch with an explicit disposable DATA_DIR for delivery sentinels. |
| MultiWatcherNativeTest.kt | a subtree that cannot be registered reports PARTIAL coverage - it never FAILS the root | `local_content_store::watch_tests::a_subtree_that_cannot_be_registered_reports_partial_coverage_it_never_fails_the_root` | Linux native backend: same locked/page.md, sibling write, Partial-only coverage, live-root and no-failure assertions; the live-root check asks the watching store rather than a second fresh store over the same path. Root skips with a reason because it bypasses permission bits. FSEvents recursively watches the root and does not require per-directory registration. |
| MultiWatcherNativeTest.kt | a fully-registerable tree reports NOTHING - silence is WHOLE, and a healthy watcher must not chatter | `local_content_store::watch_tests::a_fully_registerable_tree_reports_nothing_silence_is_whole_and_a_healthy_watcher_must_not_chatter` | Same filesystem inputs and callback assertions through LocalContentStore.watch with an explicit disposable DATA_DIR for delivery sentinels. |
| MultiWatcherNativeTest.kt | closing ONE root's watcher leaves the other live - a lost root must not take its siblings down | `local_content_store::watch_tests::closing_one_roots_watcher_leaves_the_other_live_a_lost_root_must_not_take_its_siblings_down` | Same filesystem inputs and callback assertions through LocalContentStore.watch with an explicit disposable DATA_DIR for delivery sentinels. |

Rust-only tests additionally pin FIFO delivery behind a held callback (the mutation falsifier), callback scan reentry,
one-deadline timeout and busy flush behavior, sentinel filtering and deletion, unknown native flags and all native gap
flags, missing-root eligibility, callback panic containment, ordinary event-error recovery, two-level filtering,
coverage transitions, alias-safe sentinel placement, and filename decoding/NFC normalization. Static cases are loaded
from `tests/fixtures/watcher/`; each table's case count is asserted.

Error routing: construction and close return `RootStoreError`, preserving IO versus other failures. Kotlin's store
watch construction propagates to startup ownership cleanup; server resource ownership records close failures. A poll
or liveness failure publishes WatcherDied before on_failure; an event callback's returned error logs its full source
chain and continues. Callback panics publish WatcherDied and terminate the consumer. Nothing in the Rust server
interrupts threads, so there are no interruption arms or interrupt-restoration tests.

Parity limits: native recursive FSEvents has no per-directory registration or partial registration. Its backend computes
the startup directory count with Kotlin's registration walk, pruning exclusions, ignore globs, policy and symlinks.
The backend reports that count; a per-directory backend supplies its own registration count.
Registration-seam tests above are adapted or explicitly inapplicable,
not claimed as JDK registration execution. A Rust-only root-swap test does not establish the combined store/epoch proof.
The Linux backend is implemented below; `LocalContentStore::scan` now calls the barrier (see Local store watch integration).

Additional Rust-only cleanup checks cover a panicking construction callback, backend close errors and panics,
completion of a repeated close after either failure, and unrepresentable monotonic deadlines returning typed errors
rather than panicking. Zero watch intervals are rejected as invalid input. Operator logs retain lexical absolute
normalized paths while event matching uses canonical paths. PARTIAL intervals use Kotlin duration text, including
`5m`, mixed units and fractional subsecond units; native macOS streams never enter partial coverage.
The close-join falsifier uses a short held callback rather than reproducing the JDK test's eleven-second hold.

FSEvents ownership audit: `flush_sync` already documents that success triggers delivery and establishes no channel
delivery fence. Its serial worker owns an Arc through its last native call; final release may run on any last-owner
thread after stop, invalidation and callback queue drain. Callback context ownership already pairs Box::into_raw
with Box::from_raw: create failure frees directly; start failure, spawn failure and normal completion free through
NativeStream::drop after queue drain. No CoreServices retain/release callbacks own the context, so no second free
path exists. The scaffold's unused import suppression was already absent from plainbase-fsevents; unused scaffold
suppression and the empty module re-export have also been removed from plainbase-fs.
The deferred-latency flush test already uses a four-second deadline below its five-second native latency, and its
event loop tolerates Busy and TimedOut while checking one absolute deadline. All eleven wrapper tests execute on
macOS. `drop_does_not_wait_for_a_stalled_native_flush` first failed because Drop waited for the held flush.
Drop now joins only an already-finished worker; otherwise it detaches, leaving the worker's Arc to retain the native
stream and callback context until ordered cleanup. Explicit close still returns the pollable joining handle.
`barrier_warnings_describe_immediate_refusals_truthfully` uses the existing capture helper and four fixture rows
for callback reentry, closed, finished and busy refusals. It first failed with the false ten-second warning.
The warning now distinguishes those refusals, a real expired deadline, and interrupted/refused delivery.

| Recorded watcher deviation | Kotlin behavior | Rust behavior and reason | Rust test |
| --- | --- | --- | --- |
| Liveness during event traffic | Probes only when the timed poll is idle. | Probes every liveness interval even with queued events, so traffic cannot postpone root-loss detection and retain stale delete authority. | `file_watcher::tests::event_traffic_does_not_postpone_liveness_probes` |
| Cancelled-key metadata errors | `Files.exists` treats metadata errors as gone, so the cancellation is no gap. | Only NotFound exonerates the key. Other errors fail closed because an unreadable directory cannot prove its pages were observed disappearing. | `file_watcher::tests::cancellation_metadata_errors_fail_closed_instead_of_exonerating_the_key` |
| Unreadable pruned directories (kotlin-fixes row 10) | The JDK opens an unreadable directory before Kotlin can prune exclusions, ignore globs or policy, so even an out-of-policy directory such as lost+found reports PARTIAL, COVERAGE_LOST and a full pass every 5 minutes. | Prunes first, so directories outside the watched content do not reduce WHOLE coverage or schedule recovery passes. | Pruning and unreadable-directory coverage have separate tests; no combined permission-denied pruning regression test yet. |
| Readable directories without search permission (kotlin-fixes row 11, deviation (b)) | Silently leaves subdirectories unwatched and reports WHOLE coverage. | Where readdir supplies d_type, warns for each inaccessible child and reports PARTIAL plus COVERAGE_LOST, because enumeration alone does not establish watch coverage. With DT_UNKNOWN, DirEntry::file_type falls back to lstat; EACCES skips the child just as Kotlin does. | No dedicated read-without-search permission regression test yet. |
| Close during a registration walk | ClosedWatchServiceException aborts registration: the PARTIAL retry path kills the worker; the deliver path logs an ERROR. | Abandons the walk without claiming WHOLE or reporting worker failure. Any uncovered directories already found still report PARTIAL and COVERAGE_LOST. | `watch_backend::linux::tests::close_abandons_registration_while_a_traversal_policy_is_held`, `file_watcher::tests::recheck_close_during_a_partial_retry_walk` (Linux non-root, root skips with a reason), and `abandoned_registration_reports_discovered_gaps_without_claiming_recovery`. The new Linux regression and its old-fall-through mutation require coordinator execution. |
| Symlinked content root (kotlin-fixes row 12) | Registers nothing, logs `(0 directories)` and watches nothing. | Resolves the root and watches the target, so an alias to a content root receives normal coverage. Descendant symlinks remain pruned. | No dedicated Linux symlinked-root regression test yet. |
| Linux filesystem-probe failure | Has no equivalent statfs eligibility gate. | A statfs error makes epoch_eligible false. Failure to identify the filesystem cannot establish reliable observation or authorize absence; successful probes still admit every type except Docker Desktop host shares. | `watch_backend::tests::missing_roots_are_never_eligible_for_observation_authority` exercises a real failing statfs call on Linux; the same test runs the macOS eligibility gate there. |
| inotify queue overflow (conventions break mapping) | The JDK poller signals OVERFLOW on every registered key, so one kernel overflow logs a WARN naming each watched directory and repeats the break, re-walk and full pass per key. The watcher spike report also reads a per-key OVERFLOW in the JDK once 512 events are pending on one key. | The kernel's single IN_Q_OVERFLOW (descriptor -1, at the queue tail) is one OVERFLOW break whose WARN names the root, then one re-walk and one full pass. There is no per-key cap: events the kernel queued without loss are delivered. | Mapping from synthetic masks: `watch_backend::linux::tests::ignored_unmount_overflow_unknown_keys_and_root_self_events_revoke_observation` (an unknown descriptor row carries the real descriptor -1 shape); WARN naming the root, then break, then convergence: `file_watcher::tests::overflow_warns_with_the_reported_directory_before_break_and_convergence`. The native held-consumer rename burst in `local_content_store::watch_tests::a_stalled_native_consumer_delivers_a_rename_burst_before_scan_returns` requires a real kernel overflow on Linux, adapting to the queue sysctl or explicitly skipping excessive limits. Execution of this updated Linux test awaits the coordinator root/non-root gate. |
| Root DELETE_SELF and MOVE_SELF (conventions break mapping) | The JDK registers neither, so a renamed root is found by the liveness probe and a deleted root by its IN_IGNORED. | Either event on the root's descriptor is a root key cancellation at once: ROOT_LOST when the probe fails, otherwise the WARN, WATCH_KEY_CANCELLED, re-walk and full pass. As a consequence, not tested, a root renamed away and back within one liveness interval breaks the epoch. | `watch_backend::linux::tests::ignored_unmount_overflow_unknown_keys_and_root_self_events_revoke_observation`, `file_watcher::tests::linux_root_key_events_warn_before_break_registration_and_convergence`, `file_watcher::tests::linux_root_key_callback_failure_ends_the_native_worker_with_break_before_failure` (native MOVE_SELF); the ROOT_LOST half through the shared consumer: `file_watcher::tests::macos_root_events_probe_loss_before_warning_break_registration_and_overflow` |
| Unknown watch descriptor (conventions break mapping) | The JDK poller returns without signalling for a descriptor it does not know. | Such an event is an OVERFLOW break, except the IN_IGNORED acknowledging a descriptor this backend removed itself. | `watch_backend::linux::tests::ignored_unmount_overflow_unknown_keys_and_root_self_events_revoke_observation` pins the mapping. `unmount_followed_by_ignored_cancels_once_without_an_unknown_key_break` feeds synthetic IN_UNMOUNT then IN_IGNORED records for one descriptor through the real inotify decoder and drain, and requires exactly one cancellation, no extra break and empty live/retired key sets. Coordinator Docker gates ran as root and non-root, including the red steps. |

### Linux directory watching

`FileWatcher` adds the Linux constructor with the same root/sentinel/options signature. Linux uses no sentinel
files: its sole consumer drains the nonblocking inotify fd to EAGAIN before returning a Barrier event. The
public `LinuxWatchBackend::new(root, options)` implements every existing `WatchBackend` method; directory_count
counts live registered keys rather than walk candidates. `inotify_events` preserves the event directory on
Overflow and KeyCancelled. `LINUX_WATCH_MASK` and `linux_epoch_eligible_type` allow platform-independent checks
of read-only scan activity and the Docker Desktop host-share refusal; Linux epoch_eligible retains statfs errors
as false. The macOS backend is unchanged. TwoLevels now registers new immediate child directories before their
creation callback; Linux walks no deeper than that level.

Additional Rust tests cover a real scan producing no events, a 3000-file drain fence across multiple native reads,
eventfd fence/close wakes, real IGNORED removal and recovery, permission-denied directories excluded from the key
count then recovered, excluded/hidden/symlink pruning, two-level registration at startup and on creation,
all gap and file-change mappings, root-key WARN ordering, native root-key callback failure through WatcherDied
before on_failure, initial coverage publication before worker creation, recovery's partial and final full passes, and the
default PARTIAL warning's literal `5m`. Log assertions use the existing capture helper and its dispatch guard.
Permission cases skip uid 0, whose privileges bypass mode 000. Tree data (29 rows), event mappings (17 rows) and
filesystem classifications (3 rows) live in `tests/fixtures/watcher-linux/`; every table asserts its row count.

The assigned classification rows at FileWatcherTest's registration failure and cancelled-key cases already have
platform-independent Rust tests above and remain unchanged. MultiWatcherNativeTest's fixed-permission recovery row
is now ported with its locked full-pass sequence. The `file_watcher::tests` ports of the .git churn, nested DATA_DIR,
root alias, empty-glob callback and ancestor DATA_DIR rows, plus startup count, empty-glob count, regular-file root
and root recreation, now compile on both macOS and Linux. Only sentinel-specific tests retain macOS gates, with
the reason beside each gate. The store rows above are now ported (Local store watch integration); the HTTP and
epoch integration rows remain deferred to their existing owners.

The no-reply flush test permits zero flushes when scheduling consumes the deadline before the first flush. It
still requires an incomplete result, at most one flush, a bounded elapsed time and sentinel cleanup.
`watch_backend::tests::a_directory_on_the_tmp_filesystem_is_eligible_for_observation_authority` probes a real
directory explicitly under /tmp, avoiding the Docker Desktop host-share worktree mount. It requires an accepted
filesystem and positive epoch_eligible; the gate container uses overlayfs (0x794c7630). This Linux-only positive
test and its always-false mutation ran in the coordinator's root and non-root Docker gates.

Errors remain RootStoreError::Io or Other. Construction errors propagate to FileWatcher construction cleanup;
directory IO failures are logged and returned as uncovered coverage, never sticky failure. A poll error or
KeyCancelled callback error ends the worker, publishes WatcherDied, then invokes on_failure. Ordinary change
callback errors remain contained by FileWatcher. Nothing interrupts Rust server threads; EINTR from an OS signal
retries against the same absolute poll deadline. Registration keeps encounter order for the bounded warning,
uses raw filename bytes for the OS and JVM replacement decoding for glob/policy input, never follows symlinks,
and checks deadlines instead of overflowing them.

The constructor-level `file_watcher::tests::recheck_init_emfile_reaches_the_backend_constructor` re-executes
alone, lowers RLIMIT_NOFILE, exhausts descriptors and requires the mapped inotify-init EMFILE message from
LinuxWatchBackend::new. Its Linux run and map_err-removal mutation require coordinator execution. ENOSPC
add-watch mapping remains helper-tested: inducing it needs a VM-wide inotify watch-limit sysctl change.

Mutation evidence on macOS: adding IN_OPEN (0x20) to the actual Linux mask made
`watch_backend::tests::scan_activity_is_not_in_the_linux_watch_mask` fail with left 32, right 0; removing it by
editing passed that test again. The coordinator subsequently ran Linux compilation, clippy and runtime gates
in Docker as root and non-root, including red mutations. This macOS fix run does not execute Linux; the new
close-walk and constructor-EMFILE tests still need the coordinator's Docker gate. Synthetic native records
do not establish a real unmount or kernel queue-overflow reproduction.

### Local store watch integration

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| ObservationBreakNativeTest.kt | a child the walk can NAME but not STAT makes the scan INCOMPLETE, rather than silently disappearing | `local_content_store::watch_tests::a_child_the_walk_can_name_but_not_stat_makes_the_scan_incomplete_rather_than_silently_disappearing` | Same locked/hidden.md and visible.md, complete control and root mode 0444. Skips with a reason only when the current user bypasses directory search permissions. |
| ObservationBreakNativeTest.kt | the store reports a REBIND when its tree is swapped, and stays silent when it is not | `local_content_store::watch_tests::the_store_reports_a_rebind_when_its_tree_is_swapped_and_stays_silent_when_it_is_not` | Same site/site.new populated replacement and unchanged controls; rebind exactly once, including three subsequent probes. |
| WatcherPipelineTest.kt | a 1,000-file burst converges with at most 3 rebuilds and a complete final snapshot | `plainbase-testkit/tests/watcher_pipeline.rs::a_1000_file_burst_converges_with_at_most_3_rebuilds_and_a_complete_final_snapshot` | The real watcher starts before the initial index build. A 1,000-file burst publishes all 1,000 pages and starts at most three scheduled rebuilds, including the trailing debounce window, on both hosts. |
| WatcherPipelineTest.kt | an external edit reaches the published page index : within 5s on Linux (criterion 7, page-index half) | `plainbase-testkit/tests/watcher_pipeline.rs::an_external_edit_reaches_the_published_page_index_within_5s_on_linux_criterion_7_page_index_half` | The real watcher starts before the initial index build. An external rewrite updates the rooted title in the published index. Both hosts must converge. The five-second bound applies only on Linux. |

Row counts: ObservationBreakNativeTest has four tests, the two above plus the swap and coverage rows in the file
watcher table. MultiWatcherNativeTest has five, the four watching through `LocalContentStore.watch` in the file
watcher table plus the fixed-permission row, which constructs `FileWatcher` directly and sits with the watcher
rows near the top. RootLossWatcherNativeTest has five, all in the file watcher table. FileWatcherNativeTest has
four: the touched-file and close-join rows port through the store; the other two are not applicable.

The store now implements every `ContentStore` method by delegating to its inherent methods.
`with_watch_data_dir` supplies explicit application state; `watch` creates the per-root path
`DATA_DIR/runtime/watch-sentinel/<root>` and returns an explicitly closed, joined watch handle.
The registry holds strong watcher references until successful close. Dropping a handle cannot silently remove a
live or failed worker from scan barriers. The failed-watcher regression first failed with a complete scan after
handle drop; it now stays incomplete and explicit close restores completeness.
A nested DATA_DIR must already be among the store's exclusions. Reads and watches share the same
captured liveness probe and mark-before-convergence closure, including injected probe failures.
Construction, probe and close errors remain `RootStoreError`; startup resource ownership contains
construction failures, and shutdown ownership records close failures. Native watcher callback
failure routing remains the existing watcher's responsibility.

New Rust-only checks in `local_content_store::watch_tests`:

- `scan_delivers_a_queued_overflow_break_before_returning`: drops the watch handle without close, then a complete
  scan waits behind the retained consumer and its queued overflow; the break is applied before the result is sent. Removing the
  store's barrier call failed with `complete: true` and the break still false. Restored by editing.
- `a_stalled_native_consumer_delivers_a_rename_burst_before_scan_returns`: at least 20,000 distinct-path
  renames while a consumer is held, then a one-second hold, require the scan to wait. Linux reads
  fs.inotify.max_queued_events and sizes the two-event renames beyond it, or skips with a stated reason above
  100,000 queued events to bound runtime. `rename_bursts_exceed_the_kernel_queue_or_decline_excessive_limits`
  pins five limits, including 40,000 and the skip boundary. Restoring the fixed 20,000-rename size failed
  with Some(20000) instead of Some(21024); restoring adaptation passed. Linux requires
  an actual overflow break before scan returns. On macOS neither the alternating-path burst nor
  the distinct-path burst produced a native drop; the test requires an overflow or the final native
  event before return. Actual macOS drop reproduction remains unverified, rather than treating a
  synthetic overflow as native-drop evidence. Linux root/non-root execution belongs to the coordinator.
- `a_scan_from_its_own_watch_callback_is_incomplete_without_deadlocking`: reentry fails closed.
- `a_failed_watcher_makes_scans_incomplete_until_the_handle_is_closed`: typed probe failure reaches
  failure routing and a dead watch cannot establish absence evidence.
- `closing_a_retained_handle_unregisters_its_scan_barrier`: successful repeated close removes the
  fence even while its handle remains retained.
- `nested_data_dir_sentinels_complete_scans_without_becoming_content_or_rebuild_events`: macOS and Linux
  nested state, explicit extra-root sentinel path, content event control, state exclusion and cleanup. The emptiness check runs after the watch closes, so a delivery heartbeat still pending must be removed too.
- `watch_requires_an_explicit_application_data_directory`: missing state is a typed refusal.
- `the_content_store_trait_delegates_reads_and_guarded_mutations`: executes every trait method,
  including local unconditional-write refusal and the authorized asset-write witness.

Scan-call audit: the two production domain calls are `IndexSourceReader::scan` and
`AdoptionPass::scan`. The former runs after `Captured::capture` has returned all repository reads
and epoch-establishment calls, before `confirm_epochs` and proof application. The latter runs in
`AdoptionPass::plan` under `RootLossClassifier::guarding`, which performs a probe after the call and
holds neither an epoch lock nor an application write transaction. Store registry and snapshot locks
are released before calling the delivery barrier. This is a domain-source audit, not a qualification
of the later concrete app-DB composition.

## Discussion watcher

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| DiscussionWatcherTest.kt | routing table | `discussion_watcher::tests::routing_table` | Ported all seven inputs verbatim in routing.tsv, plus four distinct rejection cases; asserts 11 cases. |
| DiscussionWatcherTest.kt | a folder created deleted or renamed in the collection raises discussion changed | `discussion_watcher::tests::a_folder_created_deleted_or_renamed_in_the_collection_raises_discussion_changed` | Ported the same ids, create/delete and moves in/out, including exact callback counts. |
| DiscussionWatcherTest.kt | nested dot plainbase reaches neither content nor the sink | `discussion_watcher::tests::nested_dot_plainbase_reaches_neither_content_nor_the_sink` | Ported both watchers, same ids and file contents, and positive content sentinel. |
| DiscussionWatcherTest.kt | the content watcher is unchanged and never hears the collection | `discussion_watcher::tests::the_content_watcher_is_unchanged_and_never_hears_the_collection` | Ported both watchers and same content sentinel/id; a delivery barrier establishes the negative content assertion. |
| DiscussionWatcherTest.kt | a symlinked plainbase is never registered or followed | `discussion_watcher::tests::a_symlinked_plainbase_is_never_registered_or_followed` | Ported the outside target/id; the backend factory is never called, including after two completed refresh passes. |
| DiscussionWatcherTest.kt | a discussion overflow rescans and never touches content | `discussion_watcher::tests::a_discussion_overflow_rescans_and_never_touches_content` | Ported two discussion roots, injected overflow, later discussion event and positive content sentinel. Rust uses a five-minute tick interval where Kotlin uses five seconds so a periodic rescan cannot satisfy the 30-second wait for both roots to react to overflow. |
| DiscussionWatcherTest.kt | replacing the collection keeps only its current watch key | `discussion_watcher::tests::replacing_the_collection_keeps_only_its_current_watch_key` | The test checks the factory's app directory argument and the replacement collection's device and inode for each of five replacements. The test derives the collection path from the app directory. Rust replaces the whole per-root backend when the collection changes identity, while Kotlin keeps the app key. Exactly one active backend stands in for Kotlin's `(2, 2)` counts and two valid keys. |
| DiscussionWatcherTest.kt | an attribute failure on one root keeps another root watched | `discussion_watcher::tests::an_attribute_failure_on_one_root_keeps_another_root_watched` | Ported the two roots and id 198 with a real permission failure instead of a JVM attribute-reader injection; restored permissions on every path. The permission-failure branch does not apply to root and prints a reason there; the coordinator also runs non-root. |
| DiscussionWatcherTest.kt | a registration IOException on one root keeps another root watched | `discussion_watcher::tests::a_registration_ioexception_on_one_root_keeps_another_root_watched` | Closed on Linux. The warning confirms that the inotify registration walk fails to open root A's app directory. Root B receives discussion 201 and root A's discussion sink stays empty. On macOS the same delivery outcome follows an access check failure before the recursive FSEvents stream starts. That failure stage is not equivalent to Kotlin's per-directory registration failure. |
| DiscussionWatcherTest.kt | a foreign interrupt stops either worker branch and warns | not applicable | Nothing in the Rust server interrupts threads. Close wakes the condition variable and native polls, then joins. The separate backend-failure test pins consumer death, continuing rescan ticks and supervisor retries. |
| DiscussionWatcherTest.kt | the first registration pass signals each root once | `discussion_watcher::tests::the_first_registration_pass_signals_each_root_once` | Closed on Linux. Each root receives one collection callback on the starting thread and has exactly two inotify watches. The chmod event named `discussions` proves the `.plainbase` watch, and creating `0x202` proves the `.plainbase/discussions` watch. On macOS the count of two describes directories covered by one recursive FSEvents stream, and delivery of `0x202` confirms collection coverage. That is not equivalent to Kotlin's two separate registrations. |
| DiscussionWatcherTest.kt | the tick fires under event traffic and re-registers a replaced plainbase | `discussion_watcher::tests::the_tick_fires_under_event_traffic_and_re_registers_a_replaced_plainbase` | Receives a periodic collection callback from the rescan thread during directory event traffic, then requires the re-registration callback to be the supervisor's post-restart signal, carrying the replacement `.plainbase` path and device/inode set by native backend setup; a periodic rescan callback does not count. Discussion 108 arrives from the replacement collection. |
| DiscussionWatcherTest.kt | a watcher that cannot start never fails content | `discussion_watcher::tests::a_watcher_that_cannot_start_never_fails_content` | Ported first-start failure then retry, positive content sentinel, zero interval and failing sink factory. |
| DiscussionWatcherTest.kt | two watches per scope root and none for other roots | `discussion_watcher::tests::two_watches_per_scope_root_and_none_for_other_roots` | Ported scoped versus read-only roots; asserts the two-directory native registration count and TwoLevels mode. |
| DiscussionWatcherNativeTest.kt | collectionEventsReachTheSinkAndNeverTheContentCallback | `discussion_watcher::tests::collection_events_reach_the_sink_and_never_the_content_callback` | Ported creation of the previously absent collection, id 1, exact event list and content isolation. |
| DiscussionWatcherNativeTest.kt | folderCreateInTheCollectionRaisesDiscussionChanged | `discussion_watcher::tests::folder_create_in_the_collection_raises_discussion_changed` | Ported id 2 and the exact single-event list. |
| DiscussionWatcherNativeTest.kt | symlinkedCollectionIsNeverRegistered | `discussion_watcher::tests::symlinked_collection_is_never_registered` | Ported outside collection and id 3; three completed refresh passes bound the empty event assertion. |
| DiscussionWatchFreshnessTest.kt | a folder moved into the collection appears and a deleted one disappears within 5 s | `plainbase-testkit/tests/discussion_watch.rs::a_folder_moved_into_the_collection_appears_and_a_deleted_one_disappears_within_5_s` | Linux only, as on the JVM. A staged directory moves in, then is deleted. The real watcher and reparser publish `ok`, then remove the row, within 5 s per wait. |
| DiscussionWatchFreshnessTest.kt | a folder made with mkdir then written converges within 5 s | `plainbase-testkit/tests/discussion_watch.rs::a_folder_made_with_mkdir_then_written_converges_within_5_s` | Linux only, as on the JVM. The empty directory yields `incomplete`. Copying its entries with their original mtimes yields `ok` with one comment. |
| DiscussionWatchFreshnessTest.kt | a folder copied marker first then comments later converges within 5 s | `plainbase-testkit/tests/discussion_watch.rs::a_folder_copied_marker_first_then_comments_later_converges_within_5_s` | Linux only, as on the JVM. The marker is copied two seconds before the three comments. The row reaches count three and state `ok`. |
| DiscussionWatchFreshnessTest.kt | a recreated discussions folder is watched again before its scan | `plainbase-testkit/tests/discussion_watch.rs::a_recreated_discussions_folder_is_watched_again_before_its_scan` | Linux only, as on the JVM. A successful native registration of the recreated path precedes its scan callback. Moving a staged discussion in afterward yields a new `ok` row. |
| DiscussionWatchFreshnessTest.kt | an in-place edit inside a folder converges within one rescan period | `plainbase-testkit/tests/discussion_watch.rs::an_in_place_edit_inside_a_folder_converges_within_one_rescan_period` | Ignores per-discussion callbacks. The 200 ms rescan advances the tick and SQLite converges to the changed, non-racy stamp within the same 5 s bounded waits as the JVM test. |
| DiscussionWatchFreshnessTest.kt | a rename out of the collection removes the row | `plainbase-testkit/tests/discussion_watch.rs::a_rename_out_of_the_collection_removes_the_row` | Linux only, as on the JVM. The live folder is renamed to a non-discussion sibling and the real watcher leads to row removal. |
| DiscussionWatchFreshnessTest.kt | twenty rounds of create comment and resolve stay fresh | `plainbase-testkit/tests/discussion_watch.rs::twenty_rounds_of_create_comment_and_resolve_stay_fresh` | Twenty writer rounds assert the single pending immediate task and the matching root summary, facts and detail before and after the manual alarm drains it. |
| DiscussionWatchFreshnessTest.kt | a malformed file becomes unreadable | `plainbase-testkit/tests/discussion_watch.rs::a_malformed_file_becomes_unreadable` | Direct settle over the malformed comment yields the `unreadable` row, exact `bad_value` reason, known facts and the root listing. |
| DiscussionWatchFreshnessTest.kt | incomplete is listed on the root and never on the page | `plainbase-testkit/tests/discussion_watch.rs::incomplete_is_listed_on_the_root_and_never_on_the_page` | Direct settle over an empty discussion directory yields the single `incomplete` root listing, known facts with no page and an empty page listing. |

Rust-only tests cover a dead backend's consumer ending while ticks and retries continue, key-cancel refresh failure,
initial collection notification before queued event delivery, per-event sink panic containment, collection panic logging,
close/join/idempotence, and deep events being left to periodic collection scans. The mutation stopped the supervisor on a
backend failure: `backend_failure_ends_its_consumer_but_ticks_and_retries_continue` failed waiting for a replacement
backend at the then-current five-second deadline (0 passed, 1 failed). Removing that mutation restores periodic recovery.

Permission diagnostics are pinned by `discussion_permission_logs_follow_the_kotlin_tick_cadence`, which runs each case
in a child test process under a process-global subscriber, so every thread is captured. It covers `.plainbase` at mode
000 and 100 and `discussions` at mode 000 for four real ticks, and recovery for `.plainbase` at 100 and `discussions` at
000. A test hook marks each refresh pass on the supervisor thread after its registration, and restores the permission
after tick 2, so the expected sequence is exact. The expected lines are the Kotlin oracle's on macOS and in Linux as
non-root: one inspection WARN on the caller at start, an INFO `resumed` and WARN pair on each failing tick, one INFO
after the repair, and nothing afterwards. Before the fix, all five cases failed: `.plainbase` at 000 logged one WARN
naming `.plainbase/discussions` under the `file_watcher` target, and the other cases logged nothing. Mutations: opening
`.plainbase` after reading the collection's attributes made `.plainbase` at 000 name `discussions` again; moving the
three shared discussion lines back to the `file_watcher` target failed this test and the first three tests below. As
root the test prints why it cannot run.
`discussion_log_partial_construction_warns_before_its_close_failure`, `discussion_log_failed_service_close_follows_the_fallback`,
`a_directory_that_vanishes_before_registration_is_an_inspection_failure` and
`an_unregistered_app_or_collection_leaves_its_retry_to_the_tick` also failed under their mutations: the close failure
logged before the fallback, the shutdown close text after a failure, a NotFound open logged nothing, and an
unregistered collection left a partial watcher running whose factory was called once.

The watcher uses the existing TwoLevels native mode and FileWatcher's failure routing. Discussion registration I/O
failures use the root-local inspection warning; service failures use the periodic-registration fallback warning.
Each supervisor pass checks, in Kotlin's order, that `.plainbase` and then `discussions` can be opened for reading, whenever Kotlin
would register that directory: no live watcher, a failed one, or a changed identity. `.plainbase` is opened before the
collection's attributes are read, and `discussions` after them and after the second read of `.plainbase`. A failed check records the failure in the root's shared failure map and starts no watcher, so the
inspection WARN and the `resumed` INFO come from the supervisor thread with Kotlin's cadence. Any error from that open is a
failure, including NotFound, which matches Kotlin's registration of a directory deleted after its attributes were
read. An app or collection that backend registration leaves uncovered fails that registration silently, after its
inspection WARN; the consumer never retries it, and the supervisor does. Every discussion line carries the
`plainbase_fs::discussion_watcher` target, including those emitted by shared FileWatcher code.
In the discussion profile a failed delivery of an ordinary event ends the consumer, while the content profile logs an
ERROR and continues; a failed key cancellation ends the consumer in both profiles. Kotlin's discussion event path has no contained ERROR: a non-I/O failure disables its service with the
fallback WARN until the next tick, which ending the consumer reproduces, and an I/O registration failure leaves the
directory unregistered until the tick, which the silent end and the supervisor's restart reproduce.
A watcher that fails during construction logs the fallback WARN before closing its backend and then any close failure,
as Kotlin's fallback does. Closing a failed watcher on a supervisor restart, or at shutdown after a failure, uses Kotlin's
fallback close text (`closing the failed discussion watch service failed`); closing a working watcher uses the
shutdown text (`closing the discussion watch service failed`).
Content-only startup, coverage, overflow, cancellation and root-loss diagnostics are suppressed for discussions.
Registration failures for unrelated immediate children are silent, since Kotlin does not register those children.
The FileWatcher close wait and every macOS backend close wait are also silent for discussions, including the
separately spawned close helper, which inherits the caller's tracing dispatcher and log profile. A slow discussion close
logs nothing, as Kotlin's discussion close does; a slow content close keeps its two warning polls.
Backend/poll, root-probe and key-cancel failures publish WatcherDied before on_failure and end that consumer.
The supervisor independently retries every 60 seconds, including during native event traffic. Per-root
(dev, ino) identities and no-follow attribute reads detect replacement and refuse symlinked app/collection directories.
Root order is retained in a Vec. UUID routing uses the domain's canonical ASCII parser; no locale, Unicode normalization,
string ordering, numeric parsing or persisted offsets are introduced. Duration overflow falls back to the safe default.
Mutexes recover poison, sink/factory panics are contained, and close wakes waits and joins rather than interrupting.

The Rust API adds an explicit private sentinel parent for the macOS backend. Each root has a native event consumer and
a shared supervisor that restarts watches, plus a rescan thread that signals every root, instead of one JVM WatchService consumer for all roots; sinks must be thread-safe.
Native causes replace JVM exception class names in the corresponding discussion diagnostics. WatchKey
identity/count hooks have no native counterpart; the tests observe backend lifecycle and actual delivered events.
The initial signal hook in FileWatcher preserves registration-before-scan and signal-before-worker ordering; existing
FileWatcher construction uses an empty hook. Construction returns RootStoreError for path normalization or a failed
spawn of the rescan thread or the supervisor. The only Kotlin caller is the composition root (`Application.kt:410-423`,
`resources.construct("discussion watcher") { DiscussionWatcher.start(...) }`); `ServerResourceOwner.construct`
(`ServerResourceOwner.kt:81-86`) rolls back construction and rethrows, so startup fails. The composition-root job
propagates this Err the same way.

| Recorded discussion watcher deviation | Kotlin behavior | Rust behavior and reason |
| --- | --- | --- |
| Linux two-level registration | Registers only `.plainbase` and `.plainbase/discussions`. | Registers `.plainbase` and every immediate directory child, using the shared TwoLevels backend. Routing still ignores unrelated children. |
| Newly created collection | Adds the collection key to the existing service. | The supervisor's next pass restarts the per-root watcher when the collection identity appears. It signals the collection once the new watcher is live, so the registration gap loses no change. |
| Initial signals across roots | One worker starts after all roots receive their initial signals. | A root's consumer can deliver events while another root receives its initial signal. Order within each sink is retained. |
| Concurrent calls to a sink | The synchronized sink serializes worker calls. | A root's consumer, the rescan thread and the supervisor can call its sink concurrently. Implementations must be thread-safe. |
| Service start failures | One WatchService for all roots: one `could not start` line at startup and one `retry failed` line per tick, whatever the number of roots, even when no root has `.plainbase`. | One watcher per root: N roots log N `could not start` lines and N `retry failed` lines per tick, and a root without `.plainbase` logs none. Per-root isolation is the chosen design, so one root's failure never stops another root's watching. |
| Restarting after an identity change | Cancelling a replaced key cannot fail, so there is no close line. | The per-root watcher is closed; a close failure of a working watcher uses the shutdown close text. |
| Permission revoked after registration | On Linux the inotify key survives and nothing is logged. On macOS the JDK's polling key dies when the directory cannot be listed, so the next poll re-registers and warns. | A live watcher is not re-opened by the supervisor, so nothing is logged on either platform until the watcher restarts for another reason. |
| Deletion after the tick's check | A deletion between attribute read and registration warns; there is no later window. | The supervisor's open covers that window and warns. A deletion after the open and before the backend's own walk is silent, and the next pass finds the directory missing, as Kotlin's attribute read does. |

## LocalDiscussionStore root resolution

The direct Rust tests in `local_discussion_store::tests` cover publication before returning
unavailability on entry and recheck, the typed unknown-root error, exact probe counts, and lexical
normalization of configured paths. No Kotlin declaration or assertion gap is assigned to these tests.

The resolver retains IO and unavailability as distinct store failures. An unregistered root keeps
the `unknown root: <name>` error as a non-IO store failure. Production wiring makes this error
unreachable. The store, sync state, reparser and boot share the `supportsDiscussions` root filter
(`DiscussionModule.kt:68,83-86,133-136`, `DiscussionBoot.kt:43`).

Reads, matches and index publication check `sync.current` before accessing the store. The reparser
checks `requireRoot`. The facade returns a pinned root without discussions (`GuardedDiscussionFacade.kt:291-293`).
The policy's topology check refuses every write to that root (`PolicyService.kt:115,126-131`).
If an unknown-root error reached a caller, the Kotlin handling would be as follows.

| Kotlin site | Handling |
| --- | --- |
| `DiscussionReparser.kt:37-45,140-148` | Contains this error and other remaining failures as `ReparseOutcome.Failed` after rethrowing `RootUnavailable`, `DiscussionPersistenceFailure` and interruption. The inner catch is closest to the store. |
| `DiscussionReparser.kt:85-86,108-116` | The stamp catch yields null. The whole-root catch logs and returns `ReparseRootResult.Failed`. |
| `DiscussionBoot.kt:66-73` | Logs the failure, records the root as unsynced with `symlink` for a `symlink:` message prefix or the message otherwise, and continues with the next root. |
| `DiscussionReads.kt:145,211,393,532,546` | The claim becomes `Unknown` at 145, the summary becomes failed at 532, and the other catches throw `DiscussionReadFailed` with the message. |
| The purge read at `DiscussionWriter.kt:353`, `DiscussionWriter.kt:389` and the primary `createFiles`, `replace` and `purge` calls | The error propagates. REST returns 500 (`KtorServer.kt:607-614`). MCP logs the error and returns an `internal` tool error (`PlainbaseMcpServer.kt:219-226,346-356`). |
| `DiscussionWriter.kt:539,575,601` | Discard warns, undo returns the exception as its failure, and publication calls `publishFailed`. |
| `SyncedDiscussionIndex.kt:23` | A stamp error propagates to the writer's publish catch. |
| `AnchorMatches.kt:111` | Throws `DiscussionReadFailed` with the message. |
| `AnchorPrecompute.kt:158` | Retries. |

Kotlin path normalization uses the JVM's captured working directory (`LocalDiscussionStore.kt:58`).
Rust calls `getcwd` during construction for a relative path, including an empty path, and returns
`Err` if that fails, for example after the working directory is removed. Absolute paths skip
`getcwd`. The store maps an empty path to the working directory because the shared
`absolute_normalized` helper rejects empty paths. Configured roots are already absolute in
production (`ConfigDecoder.kt:324-327,628`, `ResolvedStatePaths.kt:25`), so this error is unreachable.

The corresponding Kotlin store is constructed lazily (`DiscussionModule.kt:66-79`) under
`resources.construct("discussion boot")` (`Application.kt:344`). A constructor error at that
boundary would fail startup after `ServerResourceOwner.kt:81-86` rolls back and rethrows.

The local store implements the complete `DiscussionStore` port, including boot residue discovery, restore and discard.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalDiscussionStoreTest.kt | an unknown root name is a programming error | local_discussion_store::tests::an_unknown_root_name_is_a_programming_error | Calls the real visit and checks the typed non-IO registration error and original message. |

## Close-error handling

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| (Rust-only) | Successful close of an owned file | `file_atomics::tests::close_file_succeeds_for_an_owned_file` | Closes a real output file and reads back the written bytes. |
| (Rust-only) | Invalid descriptor reports the OS error | `file_atomics::tests::close_file_preserves_the_os_error_for_an_invalid_descriptor` | A real close of descriptor `-1` returns `EBADF`. Replacing the helper with a drop returned `Ok(())` and failed the test. |
| (Rust-only) | File and directory fsync report close errors | `file_atomics::tests::fsync_file_close_failure_is_reported_and_keeps_the_file_bytes`, `file_atomics::tests::fsync_directory_close_failure_is_reported_and_keeps_its_entries` | Injected `EIO` reaches the caller after fsync. File bytes and directory entries remain intact. Dropping either descriptor returned success. |
| (Rust-only) | Close failure while another process holds the lock | `data_dir_lock::tests::data_dir_lock_contention_close_failure_is_reported` | The new descriptor's injected `EIO` reaches the caller. The other process retains its lock and the marker keeps its bytes and inode. Dropping the descriptor returned `None`. |
| (Rust-only) | Acquisition failure takes precedence over close failure | `data_dir_lock::tests::data_dir_lock_acquisition_error_wins_over_close_failure` | The failed lock attempt returns `ENOLCK` after a checked close with injected `EIO`. The empty marker remains and a new process can lock it. Dropping the descriptor skipped the checked close. |
| (Rust-only) | Release reports close failure and drains parked descriptors | `data_dir_lock::tests::data_dir_lock_release_reports_close_failure_and_closes_all_parked_descriptors` | The owner and both parked descriptors close in order under the registry mutex even when one or more closes fail. The marker keeps its bytes and inode and can be locked again. Dropping the descriptors returned success. |
| (Rust-only) | Temp write close failure prevents publication | `local_content_store::write::tests::temporary_close_failure_preserves_the_target_and_removes_the_temp` | An injected `EIO` reaches the write error mapping. Original target bytes survive and the temp is removed. Dropping the descriptor reported success. When close fails inside `createTempFile`, the JVM leaves a hidden temp file and Rust removes it under the owner's clean-output ruling. |
| (Rust-only) | Reservation close failure leaves the empty reservation | `local_content_store::write::tests::reservation_close_failure_leaves_only_the_empty_reservation` | An injected `EIO` returns `Unreadable` from the reservation step. The reservation remains empty and no temp is left. Dropping the descriptor returned `Created`. |
| (Rust-only) | Temp write failure takes precedence over close failure | `local_content_store::write::tests::temporary_write_error_wins_over_close_error` | An injected `ENOSPC` from writing takes precedence over `EIO` from close. The original target bytes survive and the temp is removed. |
| (Rust-only) | Owner close failure takes precedence over unlock failure | `data_dir_lock::tests::data_dir_lock_owner_close_error_wins_over_unlock_error` | Release reports the marker path and the owner's injected `EIO` when unlock also reports `ENOLCK`. |



## LocalDiscussionStore reads

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalDiscussionStoreTest.kt | stamp and visit agree with a full read on every arm | local_discussion_store::tests::stamp_and_visit_agree_with_a_full_read_on_every_arm | Real filesystem entries exercise the visit, stamp and read variants. |
| LocalDiscussionStoreTest.kt | a stamp changes on every listing or stat change and not otherwise | local_discussion_store::tests::a_stamp_changes_on_every_listing_or_stat_change_and_not_otherwise | Checks each add, append, removal and timestamp change, plus a repeated unchanged stamp. |
| LocalDiscussionStoreTest.kt | a racy stamp is stored null and re-parsed | local_discussion_store::tests::a_racy_stamp_is_stored_null_and_re_parsed | Checks recent and future marker timestamps with the parent left at its fresh mtime. |
| LocalDiscussionStoreTest.kt | a recent or future directory timestamp is racy with aged children | local_discussion_store::tests::a_recent_or_future_directory_timestamp_is_racy_with_aged_children | Changes directory mtime with an unchanged, aged marker. |
| LocalDiscussionStoreTest.kt | a recent empty directory timestamp is racy | local_discussion_store::tests::a_recent_empty_directory_timestamp_is_racy | Checks both aged and recent empty directories. |
| LocalDiscussionStoreTest.kt | a symlinked discussion stamps stably | local_discussion_store::tests::a_symlinked_discussion_stamps_stably | Checks the exact stable symlink stamp. |
| LocalDiscussionStoreTest.kt | a symlinked comment stamp changes with the marker | local_discussion_store::tests::a_symlinked_comment_stamp_changes_with_the_marker | Checks marker changes in the presence of a comment link. |
| LocalDiscussionStoreTest.kt | an oversized recognized directory has no stamp | local_discussion_store::tests::an_oversized_recognized_directory_has_no_stamp | Includes the marker and 1,001 comments. |
| LocalDiscussionStoreTest.kt | versions derive from the bytes read without a second file read | local_discussion_store::tests::versions_derive_from_the_bytes_read_without_a_second_file_read | Checks the exact bounded digest and size suffix, the small content hash and byte-reader call counts. The injected hasher fails the test if the read hashes the file again. |
| LocalDiscussionStoreTest.kt | a stable over-cap entry found on retry has its size detail | local_discussion_store::tests::a_stable_over_cap_entry_found_on_retry_has_its_size_detail | Grows the selected file during the first read and checks the exact assembled size-cap detail after retry. The injected hasher fails the test if the read hashes the file again. |
| LocalDiscussionStoreTest.kt | the narrowed read reads only what is named | local_discussion_store::tests::the_narrowed_read_reads_only_what_is_named | Checks selected opens, filename order and the total regular-comment count. |
| LocalDiscussionStoreTest.kt | a file that changes identity during both reads fails as retryable I/O | local_discussion_store::tests::a_file_that_changes_identity_during_both_reads_fails_as_retryable_io | Replaces the inode with identical bytes on each attempt. Checks exact failure, retry count and the leaf's typed IO result. |
| LocalDiscussionStoreTest.kt | a file that becomes a directory during its read fails | local_discussion_store::tests::a_file_that_becomes_a_directory_during_its_read_fails | Replaces the leaf with a directory and checks that only one attempt opens it. |
| LocalDiscussionStoreTest.kt | a mode-000 comment over the bound is not opened | local_discussion_store::tests::a_mode_000_comment_over_the_bound_is_not_opened | Checks the over-limit count, retained marker and marker-only body read. |
| LocalDiscussionStoreTest.kt | a symlinked discussions directory is refused | local_discussion_store::tests::a_symlinked_discussions_directory_is_refused | Checks the precise read path and actual visit refusal. |
| LocalDiscussionStoreTest.kt | a symlinked discussion directory is reported and listed | local_discussion_store::tests::a_symlinked_discussion_directory_is_reported_and_listed | Checks the exact read path and the actual visitor's ID and link flag. |
| LocalDiscussionStoreTest.kt | a marker symlink is refused on normal and over-limit reads | local_discussion_store::tests::a_marker_symlink_is_refused_on_normal_and_over_limit_reads | Checks the marker obstruction below and above the comment limit. |
| LocalDiscussionStoreTest.kt | a live read failure is failed | local_discussion_store::tests::a_live_read_failure_is_failed | Injects a byte read IO failure and checks its unchanged cause on a live root. |
| LocalDiscussionStoreTest.kt | a vanished root throws root unavailable | local_discussion_store::tests::a_vanished_root_throws_root_unavailable | Removes the root and checks the callback and typed unavailable result from visit. |
| LocalDiscussionStoreTest.kt | a root lost mid read throws root unavailable | local_discussion_store::tests::a_root_lost_mid_read_throws_root_unavailable | Removes the root between the byte read and the second attribute snapshot. |
| LocalDiscussionStoreNativeTest.kt | vanishedRootThrowsRootUnavailable | local_discussion_store::tests::vanished_root_throws_root_unavailable | Checks typed unavailability from the real read after deletion. |
| LocalDiscussionStoreNativeTest.kt | stampAndVisitAgreeWithAFullRead | local_discussion_store::tests::stamp_and_visit_agree_with_a_full_read | Checks actual visit, stamps, read arms and assembly of an empty discussion. |
| LocalDiscussionStoreNativeTest.kt | aTransientChildChangesTheAgedDirectoryStamp | local_discussion_store::tests::a_transient_child_changes_the_aged_directory_stamp | Checks that transient membership changes the stamp and makes the directory racy. |

The Rust-only visitor tests use the actual collection walk to check distinct early break and
visitor IO results, including the root recheck on IO. Additional tests cover listing precedence,
known-entry reads, selected links over the count limit, a link swap during a byte read, scan hooks
and canonical names. The Java fixture oracle checks exact framing for three stamp snapshots.

The Rust-only test `local_discussion_store::tests::a_recent_or_future_child_stamp_is_racy_with_an_aged_directory` ages the parent to isolate the effect of recent and future child timestamps.

The discussion read and stamp paths drop read handles and directory streams without reporting close errors. `directory_has_entries` also drops its directory stream without reporting close errors during rollback and `cleanup_empty_id_directory`. Dropping these local read-only descriptors has no observable effect on a client, operator or file.

## Discussion watcher test deadlines

The shared wait gives asynchronous conditions up to 30 seconds, including the permission child's tick sequence. This relaxes every fixed wait in `DiscussionWatcherTest.kt` (3 and 5 seconds) and the 5-second loops in `DiscussionWatcherNativeTest.kt`. None of those Kotlin time bounds separated an event from a tick.
The overflow test sets a five-minute tick interval so the shared wait for both roots observes the overflow rescan.

## Discussion creation

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| LocalDiscussionStoreTest.kt | create refuses an entry over its cap | local_discussion_store::tests::create_refuses_an_entry_over_its_cap | Checks the exact over-cap failure, no residual and no ID directory. |
| LocalDiscussionStoreTest.kt | a stat failure after creating the discussion directory reports a residual | local_discussion_store::tests::a_stat_failure_after_creating_the_discussion_directory_reports_a_residual | Checks residual reporting and retention of a created directory whose identity could not be read. |
| LocalDiscussionStoreTest.kt | symlinked collection is refused and never followed | local_discussion_store::tests::symlinked_collection_is_refused_and_never_followed | Checks the refusal, visit result and untouched external target. |
| LocalDiscussionStoreTest.kt | a regular file where a directory belongs reads as absent and refuses writes | local_discussion_store::tests::a_regular_file_where_a_directory_belongs_reads_as_absent_and_refuses_writes | Checks absent visit, refusals for both obstructions and both exact WARN messages. |
| DiscussionProjectionNativeTest.kt | metadataScanEnforcesGlobalSymlinkAndTooManyPrecedence | local_discussion_store::tests::metadata_scan_enforces_global_symlink_and_too_many_precedence | Creates the marker through the real store, then checks comment-link, count and marker-link precedence. |
| DiscussionProjectionNativeTest.kt | knownEntryReadKeepsNoFollowGuards | local_discussion_store::tests::known_entry_read_keeps_no_follow_guards | Creates the marker through the real store, then checks known-entry reads with leaf and directory symlinks. |
| LocalDiscussionStoreNativeTest.kt | symlinkedCollectionIsRefusedAndNeverFollowed | local_discussion_store::tests::native::symlinked_collection_is_refused_and_never_followed | Checks create refusal, symlinked full read and the untouched external target. |

The rollback identity control keeps the original inode alive while replacing the published entry. With the identity comparison removed, rollback deletes the replacement despite its matching digest, length and mtime.

Create reports caught filesystem failures as `StoreWrite::Failed` and rechecks root liveness through the ordinary rooted boundary. A provider failure obtaining a random suffix escapes as `RootStoreError::Other`, like a JVM provider exception. `DiscussionWriter.start` and `addComment` propagate failures thrown by the store before `persist`. The transport catch sites are listed in the root resolution table above.

## Discussion replacement and purge

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalDiscussionStoreTest.kt | a same size same mtime edit refuses the cas | local_discussion_store::tests::a_same_size_same_mtime_edit_refuses_the_cas | Edits the target in place during temp preparation. Checks the mismatch token and retention of equal-size, equal-mtime edited bytes. |
| LocalDiscussionStoreTest.kt | create and replace do not write through a planted temp symlink | local_discussion_store::tests::create_and_replace_do_not_write_through_a_planted_temp_symlink | Both operations hit the planted link. Checks both failures, the retained link and sentinel, the unchanged existing comment and the absent new comment. |
| LocalDiscussionStoreTest.kt | stale replace and stale purge are mismatches | local_discussion_store::tests::stale_replace_and_stale_purge_are_mismatches | Checks both mismatch tokens, unchanged newer bytes and absence of temps and tombstones. |
| LocalDiscussionStoreTest.kt | a same-content identity change during replace carries the current version | local_discussion_store::tests::a_same_content_identity_change_during_replace_carries_the_current_version | Swaps in an identical file during the first hash and checks the mismatch version, two hash calls, original bytes and temp cleanup. |
| LocalDiscussionStoreTest.kt | a purge hash failure moves back | local_discussion_store::tests::a_purge_hash_failure_moves_back | An IO failure while hashing the tombstone restores the file and reports a non-residual failure. |
| LocalDiscussionStoreTest.kt | a purge whose move back is blocked keeps the tombstone | local_discussion_store::tests::a_purge_whose_move_back_is_blocked_keeps_the_tombstone | Recreates the target during the mismatching tombstone hash. Checks the residual, recreated target and retained tombstone bytes. |
| LocalDiscussionStoreTest.kt | a purge whose hash and move back both fail keeps the tombstone | local_discussion_store::tests::a_purge_whose_hash_and_move_back_both_fail_keeps_the_tombstone | Recreates the target and fails the tombstone hash. Checks both causes in the residual, recreated target and retained tombstone bytes. |
| LocalDiscussionStoreNativeTest.kt | staleVersionReplaceIsMismatchAndKeepsBytes | local_discussion_store::tests::stale_version_replace_is_mismatch_and_keeps_bytes | Reuses the native fixture bytes, replaces successfully, retries with the stale version and reads back the accepted bytes. |

The metadata-only recheck let `a_same_size_same_mtime_edit_refuses_the_cas` return `Written` and overwrite `external`. Restoring the content hash recheck preserves the edit and returns its version.

Rust-only checks cover the final identity check after hashing, cleanup-error precedence, default temp permissions and no call to `FileAtomics::fsync`, verification of moved bytes, rollback on an unwind, and an over-cap file moved byte-exactly to a canonical tombstone name. Injected `EINVAL`, `ENOTSUP`, `ENOSYS` and `EPERM` cover successful purge, successful rollback and refusal of an existing target. Injected `EACCES` verifies the source-and-target error message and that the source stays in place and the target stays absent. A separate check removes the entry after hashing and verifies the source-only failure message.

Race deviation from the JVM. When the kernel and filesystem support `NOREPLACE`, purge and rollback never overwrite a recreated target. On `EINVAL`, `ENOTSUP`, `ENOSYS` or `EPERM`, they use the JVM's lstat-then-rename sequence, which can overwrite a target recreated between the check and the rename. On that fallback, if two concurrent races leave the source missing and the target present, Rust names the target in the error where the JVM names the source.

Replace and purge map caught filesystem IO to `StoreWrite::Failed`. The rooted boundary still lifts a vanished root, which `DiscussionWriter.undo` rethrows. Other escaping errors propagate from primary writes and become failed undo when raised during undo. The transport catch sites are listed in the root resolution table above.

## Discussion boot residue and tombstones

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalDiscussionStoreTest.kt | boot sweep removes only aged temps and empty directories | local_discussion_store::tests::boot_sweep_removes_only_aged_temps_and_empty_directories | Checks the aged and recent canonical temps, unrelated temp, empty ID directory and retained ID directory. |
| LocalDiscussionStoreTest.kt | purge tombstones and restore brings back exact bytes | local_discussion_store::tests::purge_tombstones_and_restore_brings_back_exact_bytes | Parks the same 600 KiB byte pattern, confirms it is absent from selected reads and restores all bytes. The bounded boot read declines the over-cap tombstone. |
| LocalDiscussionStoreTest.kt | discard reports success when empty-directory cleanup fails after deletion | local_discussion_store::tests::discard_reports_success_when_empty_directory_cleanup_fails_after_deletion | Injects only the directory deletion error. Checks success, retained directory, removed tombstone and the exact warning. |
| LocalDiscussionStoreTest.kt | a file created at the target name after the move survives | local_discussion_store::tests::a_file_created_at_the_target_name_after_the_move_survives | Recreates the target inside the tombstone hash seam and checks its bytes before and after discard and the removal of the parked name. |
| LocalDiscussionStoreTest.kt | restore never clobbers a recreated entry | local_discussion_store::tests::restore_never_clobbers_a_recreated_entry | Checks the recreated bytes, `Exists` and the retained tombstone bytes. |
| LocalDiscussionStoreTest.kt | discard failure leaves an ignored tombstone | local_discussion_store::tests::discard_failure_leaves_an_ignored_tombstone | Injects a tombstone delete error and checks its cause and residual flag, the empty ordinary read and retained parked bytes. |
| LocalDiscussionStoreTest.kt | an id directory symlink refuses every write and leaves its target alone | local_discussion_store::tests::an_id_directory_symlink_refuses_every_write_and_leaves_its_target_alone | Checks all five write refusals, their exact warnings and an empty external target. |
| LocalDiscussionStoreTest.kt | known comment symlinks are debug-logged on reads and warn on writes | local_discussion_store::tests::known_comment_symlinks_are_debug_logged_on_reads_and_warn_on_writes | Checks the selected read and both write refusals, their log levels and messages and the untouched external bytes. |
| LocalDiscussionStoreNativeTest.kt | purgeMovesToTombstoneAndRestoreIsByteExact | local_discussion_store::tests::purge_moves_to_tombstone_and_restore_is_byte_exact | Creates the original short native fixture through the store, parks it and checks both the bounded tombstone read and the restored bytes. |
| LocalDiscussionStoreNativeTest.kt | bootSweepRemovesOnlyAgedTempsAndEmptyDirectories | local_discussion_store::tests::native::boot_sweep_removes_only_aged_temps_and_empty_directories | Uses the native fixture's fixed instant, removes the aged temp and its now-empty directory and keeps the fresh temp and ordinary file. |

Rust-only coverage checks the inclusive millisecond cutoff, canonical lowercase artifact names, no-follow ID and file
classification, both tombstone target states, typed sweep obstructions and best-effort cleanup warnings. Tombstone
calls reject a mismatched entry name and preserve a parked symlink. An injected unsupported no-replace move checks the
shared fallback with a target recreated after the restore inspection, followed by a successful fallback after removal.

The explicit restore guard returns `Exists` for a preexisting target. With that guard removed, the no-replace move
still preserves the target and the test fails on `Failed` versus `Exists`. With both protections replaced by an
unconditional rename, the same test fails on the overwritten bytes. The preceding race deviation for the
lstat-then-rename fallback also applies to restore.

Sweep and tombstone-read IO stays typed through the rooted boundary to the per-root catch in
`DiscussionBoot.kt:66-74`, which logs and marks the root unsynced. The sweep's `symlink:` prefix selects the
boot sync cause `symlink`. Restore and discard map caught IO to `StoreWrite::Failed` and let the rooted boundary
lift a vanished root. `DiscussionWriter.kt` handles typed unavailability at its undo and committed-purge cleanup
boundaries. An ordinary discard error carries a residual. Failure to clean up an empty directory after successful
discard only warns.

## File watcher delivery heartbeat

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | silent event loss schedules a pass | `file_watcher::tests::a_backend_that_silently_loses_events_still_schedules_a_converging_pass` | A backend that delivers nothing and refuses every flush stands in for FSEvents under a saturated fseventsd. With a 100 ms heartbeat timeout an overflow pass arrives within 2 s, and the sentinel directory is empty after close. Before the heartbeat existed no pass arrived in 2 s (exit 101). |
| none (Rust-only) | delivered heartbeats add no pass | `file_watcher::tests::a_backend_that_delivers_its_heartbeats_gets_no_extra_pass` | A backend that relays every sentinel file reports at least 10 heartbeats over about 50 ticks, and the watcher schedules no pass. A heartbeat that delivered an overflow on every tick failed it with 48 passes against 0 (drill, edited back). Before the heartbeat existed it failed with no heartbeat relayed. |
| none (Rust-only) | recovery after a gap | `file_watcher::tests::delivery_resuming_after_a_gap_schedules_exactly_one_more_pass_then_quiet` | While the backend is deaf, at least two passes arrive within 3 s. Once it relays again, exactly one pass follows the first relayed heartbeat, then none for 500 ms. Before the heartbeat existed it failed with no pass while deaf. |
| none (Rust-only) | a silent gap breaks the epoch | `plainbase-testkit/tests/watch_delivery_gap.rs::a_silent_delivery_gap_breaks_the_epoch_so_a_page_deleted_in_the_gap_is_not_proven_gone` | An observed root opens its epoch over two pages. A watcher whose backend delivers nothing is then installed with `on_break` wired to the epoch, and one page is deleted. The heartbeat's OVERFLOW break revokes the epoch, so the next complete scan mints no EPOCH proof and the binding is not retired. Before the heartbeat existed that scan retired it (exit 101). |
| none (Rust-only) | heartbeat bookkeeping stays bounded | `file_watcher::tests::heartbeat_bookkeeping_stays_bounded_over_many_ticks` | Over about 100 ticks on a relaying backend (at least 50 heartbeats relayed), the in-memory sentinel list never holds more than 3 entries and no pass runs. With the line that removes a settled heartbeat's entry deleted, it failed with 95 entries after 96 heartbeats (drill, edited back). |
| none (Rust-only) | a sustained gap warns once | `file_watcher::tests::a_sustained_silent_gap_warns_once_and_never_reports_a_queue_overflow` | A backend that delivers nothing gets at least five gap passes; the captured log holds the heartbeat warning exactly once and no queue-overflow line. When the heartbeat pass was delivered as a synthetic overflow it failed with one heartbeat warning followed by five queue-overflow warnings. |

FSEvents can stop passing events to the callback with no drop flag. With four processes creating and deleting
files, two probes never delivered 58 of 100 and 59 of 90 markers, nearly all written during the load, even 70 to
100 s after it ended, and no callback carried MustScanSubDirs, UserDropped or KernelDropped. Each liveness tick therefore writes a
`barrier-heartbeat-*` file into the private sentinel directory. One still unreported after `heartbeat_timeout`
(default `BARRIER_TIMEOUT`, 10 s) gets an overflow's OVERFLOW break, re-registration and full pass on every tick while
the gap lasts, and once more when a heartbeat is reported again. The watcher logs only the heartbeat's own warning, once
per gap, and never the queue-overflow warning, because no queue overflowed. The break keeps the OVERFLOW cause, since an
unflagged loss is the same hole (an unknown set of events dropped), so each tick's break still logs the epoch's
"BROKE (OVERFLOW)" warning. Each heartbeat file is removed at the tick that
settles it and the rest when the consumer exits; the `barrier-` prefix lets construction remove any a crashed process
left. Linux has no sentinel directory and is unaffected.

On macOS the discussion watcher gets the same heartbeat: its `MacWatchBackend` has a sentinel directory, its
liveness interval is the 60 s rescan interval and its timeout the default 10 s (`discussion_watcher.rs:206-224`,
`:526-542`). A gap delivers the overflow marker, which signals every root's collection sink
(`discussion_watcher.rs:158-162`). That is harmless: the rescan thread already signals each root's collection every 60 s.

Residual: a lost event between two delivered heartbeats is not detected. A temporary test whose backend relayed only
heartbeat files retired a page deleted between them, with no break (drill, removed by editing). The same hole delays
convergence: an external edit whose event is lost between two delivered heartbeats stays unindexed until a later
event or pass. The probes show that partial loss: m-0018 and m-0026 arrived inside otherwise lost runs
(`probe-churn4.log:194`, `probe-churn4-dock.log:167`, the summaries of the two probes). The heartbeat
therefore does not by itself make FSEvents continuity sound evidence for absence, and the owner ruled macOS roots
ineligible for epoch authority: the macOS `epoch_eligible` now returns false for every root, as the Linux variant does
for Docker Desktop shares. `watch_backend::tests::a_local_apfs_directory_watched_through_fsevents_is_never_eligible_for_observation_authority`
pins it on local APFS, the most favourable macOS root; it failed on the previous APFS rule before the change.
[`start_content_watcher`](../../crates/plainbase-cli/src/application.rs) consults `epoch_eligible` before declaring a
local root observed. Deleted pages still leave the published index on rebuild, and their bindings stay in limbo
until another source proves the deletion. Rooted discussion reads report `unavailable` while the binding is in limbo.

Not tested: content on an external volume with the data directory, and so the heartbeat, on the boot volume. One
FSEvents stream carries both paths, so a gap on the content volume is likely detected, but that is unverified: every
loaded run had the root and the sentinel on the boot volume.

JVM difference: the JVM server's macOS watcher is the JDK's polling watch service. JDK 21's
`BsdFileSystem.newWatchService` returns `PollingWatchService`, which lists each registered directory every 2 s and
compares modification times, so it does not depend on fseventsd and a saturated fseventsd cannot make it miss an
edit. The server's JDK 25 toolchain was not available to check; `FileWatcher.kt`'s platform note also says macOS uses
the JDK's polling implementation. The Rust server uses FSEvents and needs the heartbeat to notice silent loss.

`plainbase-testkit/tests/watcher_pipeline.rs` under the same load (four churn processes on another volume for 130 s,
one load per run): before the heartbeat, 0 of 3 runs passed (1 of 6 tests); after it, 3 of 3 runs passed (6 of 6 tests), each in 20 to 26 s against about 4 s with no load, and the burst stayed within three rebuilds.

`file_watcher::tests::sentinels_are_consumed_without_content_callbacks_and_removed_after_the_barrier` now runs with a
60 s liveness interval, so no heartbeat shares the sentinel directory it asserts empty.

## Discussion watcher periodic rescan

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | a stalled watcher restart cannot hold back the periodic rescan | `discussion_watcher::tests::a_stalled_watcher_restart_cannot_hold_back_the_periodic_rescan` | Every backend construction after the first blocks until the test releases it. Displacing and recreating the collection makes the supervisor restart the watch and block there; once it has, a discussion directory moved into the new collection must be followed by a collection signal within the shared 30 s wait. Before the rescan thread existed it failed after the full wait with no signal (`evidence-dw-macos/red-a_stalled_watcher_restart_cannot_hold_back_the_periodic_rescan.log`, exit 101); it now passes in under a second. |

Kotlin's tick registers a key for a new or replaced directory and then signals the collection, on its one worker
thread. Registering a key is cheap, so a slow registration never delays the signal. The Rust supervisor replaces the
whole per-root watcher on an identity change, and on macOS that closes one FSEvents stream and starts another. Both are
calls into fseventsd that the code does not bound: under a load average of 75 one `FSEventStreamStart` took 5.18 s.
While the supervisor signalled only after its refreshes, that held back every root's periodic scan, and a discussion
moved into a recreated collection reached its row 5.4 s after the move. Its event was lost as well: the replaced stream
was closed before reporting it, and a new stream starts from the present.

Periodic signals therefore come from their own thread, `plainbase-discussion-rescan`, which only signals each root's
collection, in root order, and owns `tick_count_for_test`. The supervisor keeps the refreshes and signals a root's
collection once more after any refresh that started a new watcher, so changes made between the old watch's close and
the new one's start are scanned as soon as the new watch is live.
`the_tick_fires_under_event_traffic_and_re_registers_a_replaced_plainbase` pins that signal: the callback that carries
the replacement `.plainbase` registration must come from the supervisor's post-restart signal, not a periodic rescan.
With that signal removed, leaving a plain refresh call, it failed after the 30 s wait
(`evidence-dw-macos/red-post-restart-signal-removed.log`, exit 101). Close stops and joins both threads, and the
supervisor still closes every native watch before its join completes. A restart adds one collection signal to the
periodic ones; the reparse executor folds a signal that arrives while a root scan is pending or running into at most
one rerun.

Tests that waited on ticks to mean refresh passes now count completed supervisor passes through a test-only counter:
`a_symlinked_plainbase_is_never_registered_or_followed`, `symlinked_collection_is_never_registered`,
`an_unregistered_app_or_collection_leaves_its_retry_to_the_tick` and `linux_discussion_log_native_replacements_are_silent`.
The permission cadence child arms a test-only hook before it starts the watcher. The hook runs on the supervisor after
every pass, from the first, where its sink callback used to run, and stops the supervisor itself after the last pass;
its expected lines are unchanged.
`the_tick_fires_under_event_traffic_and_re_registers_a_replaced_plainbase` requires its traffic-time callback from the
rescan thread and its re-registration callback from the supervisor's post-restart signal.

## Fallible identity rebind

Kotlin's liveness probe rebinds by compare-and-set and then calls `onRebind`; an exception from the callback leaves the
new tree bound and escapes through `available()` (`BootRootSignals.broke` throws when its delivery fails or its startup drain already failed).
`fallible_root_liveness_probe` and `LocalContentStore::with_fallible_identity_rebind` carry that failure as the
callback's `RootStoreError`, returned unchanged by the probe that won the rebind; later probes answer the new tree as
live. `root_liveness_probe` and `with_on_identity_rebind` keep their signatures and run on the same probe with a
callback that cannot fail (`Infallible`), so no caller changed. The existing infallible tests stay green:
`liveness_distinguishes_changed_blank_trees_from_populated_deployments`,
`absent_roots_bind_to_the_first_tree_without_announcing_a_deploy`,
`a_replaced_tree_with_content_is_a_deploy_not_a_loss_the_probe_rebinds_and_the_root_keeps_serving`,
`an_explicit_root_probe_wins_in_both_builder_orders`,
`the_store_reports_a_rebind_when_its_tree_is_swapped_and_stays_silent_when_it_is_not` and
`a_tree_swapped_at_the_same_path_always_breaks_the_epoch_the_probe_and_the_watcher_cover_each_other`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | a failed rebind announcement is returned once, then the redeployed tree serves | `local_content_store::read_tests::a_failed_rebind_announcement_is_returned_once_and_the_redeployed_tree_then_serves` | A scanned store gets a rebind callback that counts and fails. The unchanged tree answers `Ok(true)` with no call; after the populated replacement the first `available()` returns the callback's `RootStoreError::Other` with its message unchanged, the second returns `Ok(true)`, the callback ran once and the root was never marked lost. Discarding the callback's error in the probe failed this test alone in the full `plainbase-fs` run (`evidence-fs-rebind/red-discard-fallible-rebind-error.log`, exit 101). |
