# Ledger: fs/filesystem

One row per Kotlin test assigned to or directly exercising this unit. Parameterized Kotlin names retain their placeholders unless a case has a distinct disposition.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| LocalThemeStylesheetsTest.kt | embedded theme builtins contain both complete nonempty bundled resources | deferred | HTTP embeddedThemeBuiltins and bundleResourceBytes are outside this job and not ported. |
| LocalThemeStylesheetsTest.kt | a missing embedded $missing refuses with its resource name | deferred | HTTP embeddedThemeBuiltins and bundleResourceBytes are outside this job and not ported. |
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
| LocalThemeStylesheetsTest.kt | a replacement before channel open serves the complete new bytes | `local_theme_stylesheets::tests::a_replacement_before_channel_open_serves_the_complete_new_bytes` | Ported with the same inputs and expected values, except the Kotlin precondition `isRegularFile(path, NOFOLLOW_LINKS)` is not asserted. |
| LocalThemeStylesheetsTest.kt | a replacement after channel open serves the old bytes then the fresh bytes | `local_theme_stylesheets::tests::a_replacement_after_channel_open_serves_the_old_bytes_then_the_fresh_bytes` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | growth after the precheck is measured by the channel and rejected as oversize | `local_theme_stylesheets::tests::growth_after_the_precheck_is_measured_by_the_channel_and_rejected_as_oversize` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | a symlink swapped in after the precheck is unreadable and never serves its sentinel | `local_theme_stylesheets::tests::a_symlink_swapped_in_after_the_precheck_is_unreadable_and_never_serves_its_sentinel` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | zero-length channel reads continue until the complete stylesheet is served | `local_theme_stylesheets::tests::zero_length_channel_reads_continue_until_the_complete_stylesheet_is_served` | Ported with the same inputs and expected values; parameterized cases run in one Rust test. |
| LocalThemeStylesheetsTest.kt | injected open unreadability falls back for both public sheets without echoing its message | `local_theme_stylesheets::tests::injected_open_unreadability_falls_back_for_both_public_sheets_without_echoing_its_message` | Ported with the same inputs and expected values, except the Kotlin `isRegularFile` preconditions on both files are not asserted; the exact-message assertion covers `shouldNotContain "injected"`. |
| LocalThemeStylesheetsTest.kt | a successful read closes its channel exactly once | `local_theme_stylesheets::tests::a_successful_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values, except Kotlin's separate `delegates.size shouldBe 1` is not asserted; the close count across all opened channels must be 1. |
| LocalThemeStylesheetsTest.kt | an oversize read closes its channel exactly once | `local_theme_stylesheets::tests::an_oversize_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values, except Kotlin's separate `delegates.size shouldBe 1` is not asserted; the close count across all opened channels must be 1. |
| LocalThemeStylesheetsTest.kt | an invalid UTF-8 read closes its channel exactly once | `local_theme_stylesheets::tests::an_invalid_utf_8_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values, except Kotlin's separate `delegates.size shouldBe 1` is not asserted; the close count across all opened channels must be 1. |
| LocalThemeStylesheetsTest.kt | an empty read closes its channel exactly once | `local_theme_stylesheets::tests::an_empty_read_closes_its_channel_exactly_once` | Ported with the same inputs and expected values, except Kotlin's separate `delegates.size shouldBe 1` is not asserted; the close count across all opened channels must be 1. |
| LocalThemeStylesheetsTest.kt | a mid-read IOException closes its channel exactly once and is unreadable | `local_theme_stylesheets::tests::a_mid_read_ioexception_closes_its_channel_exactly_once_and_is_unreadable` | Ported with the same inputs and expected values, except Kotlin's separate `delegates.size shouldBe 1` is not asserted; the close count across all opened channels must be 1. |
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
| LocalThemeStylesheetsNativeTest.kt | symlinkedThemesDirectoryIsNotRegular | `local_theme_stylesheets::tests::native::symlinked_themes_directory_is_not_regular` | Delegates to `a_symlinked_themes_directory_is_not_regular_and_serves_the_builtin`; the native precondition `Files.isRegularFile(data.resolve(leaf.value))` (the leaf is reachable through the symlink) is not asserted. |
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
| FileAtomicsRealNativeTest.kt | a symlink's real path escapes the content root under native-image | `file_atomics::tests::copy_replace_follows_a_source_symlink_outside_the_content_root` | Adapted: the Kotlin test checks only `toRealPath`, and the root-containment check that relies on it lives in the unported LocalContentStore. The Rust test links a file outside the root and asserts that `RealFileAtomics::copy_replace` follows the source symlink and copies its bytes. |
| ThemeEndpointTest.kt | $mode GET $path serves exact CSS | deferred | plainbase-http theme routes and REST harness are not ported; adapter byte behavior is covered directly here. |
| ThemeEndpointTest.kt | $mode GET $path with a query serves the same exact CSS | deferred | plainbase-http theme routes and REST harness are not ported. |
| ThemeNamespaceTest.kt | $method $path has its observed encoded routing family | deferred | GET selected-CSS cases require the unported HTTP routing/auth harness; other methods test routing, not this adapter. |
| LocalContentStoreExoticFsTest.kt | a pass-through FileAtomics behaves identically to the production default | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | asset write fails closed when hardlinks are unavailable | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | page create falls back to reserve-then-move and lands the full bytes | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | the fallback's 0-byte reservation is observable when the content move begins | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | a move failure on the fallback deletes the reservation and does not wedge the path | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | the copy+delete fallback lands the full bytes for write and CAS | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | a CAS copy-fallback failure reports Unreadable with targetMutated = true and leaves the target mutated on disk | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | a racing page create preserves the winning file and cleans up its temporary file | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | a racing asset create preserves the winning file and cleans up its temporary file | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreExoticFsTest.kt | an atomic CAS move failure reports the target as unmutated and cleans up its temporary file | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | a second create of the same id is exists | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | a failed marker link removes what the create wrote | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | a failed comment create in an existing discussion is not a residual | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | a later put that exists rolls back and fails | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | a failed rollback reports a residual | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | create rollback leaves an identity-changed entry and reports a residual | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | atomic move unavailable fails closed | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreTest.kt | a root lost mid replace throws root unavailable | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalDiscussionStoreNativeTest.kt | createIsExclusiveAndLinksTheMarkerLast | deferred | LocalDiscussionStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreRootLossNativeTest.kt | CAS Unreadable on a gone root is RootUnavailable - NEVER 503 content_unreadable | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreRootLossNativeTest.kt | a CLEANUP throw on a GONE root is classified - the classifier sits at the frame's EXIT, not at its outcomes | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| LocalContentStoreRootLossNativeTest.kt | a CLEANUP throw on a LIVE root still escapes as today's raw fault - and that is deliberate | deferred | LocalContentStore is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ManagedRootsFileNativeTest.kt | the promote is atomic and a failed promote leaves the previous file intact | deferred | ManagedRootsFile is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ManagedRootsFileNativeTest.kt | a filesystem with no ATOMIC_MOVE degrades to copy-replace rather than throwing | deferred | ManagedRootsFile is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ManagedRootsFileNativeTest.kt | a copy-fallback that fails mid-write restores the previous roots dot conf byte-identically | deferred | ManagedRootsFile is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ManagedRootsFileNativeTest.kt | a copy-fallback that fails on the FIRST promote leaves no partial roots dot conf behind | deferred | ManagedRootsFile is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ManagedRootsFileNativeTest.kt | a copy fallback that lands the WRONG BYTES while reporting success is caught, and the previous file restored | deferred | ManagedRootsFile is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ObjectMirrorApplyFailureTest.kt | GET-heal apply failure - map-absent CAS whose read-back heal write throws still resolves correctly, no NPE | deferred | ObjectContentStore and its mirror/apply harness is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ObjectMirrorApplyFailureTest.kt | precondition read-back heal failure - Mismatch still serves the authoritative bucket bytes, entry stays absent | deferred | ObjectContentStore and its mirror/apply harness is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ObjectMirrorApplyFailureTest.kt | hydrate-apply failure - boot does NOT fail on a single-key mirror-write error, the key stays absent | deferred | ObjectContentStore and its mirror/apply harness is outside this job and not ported; this test exercises its FileAtomics-dependent fallback or publication behavior. |
| ObjectContentStoreConcurrencyTest.kt | poll-apply failure (JVM FileAtomics fault-injection twin): one key's mirror write throws, is skipped (entry absent), and the batch continues for the other key | deferred | ObjectContentStore and HybridFixture are outside this job and not ported; this test exercises FileAtomics-dependent mirror publication. |

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| test/.../filesystem/LocalContentStoreTest.kt | dot-prefixed entries and .git directories are excluded from the scan | deferred | Requires the unported LocalContentStore scan and policy. Rust-only rule fixtures test the dot-entry decision directly. |
| test/.../filesystem/LocalContentStoreTest.kt | content.ignore globs exclude matching paths | deferred | Requires the unported LocalContentStore scan. Rust-only rule fixtures use the same drafts and drafts/** patterns and keep.md and drafts/wip.md paths. |
| test/.../filesystem/LocalContentStoreTest.kt | read/stat/list on a gitignored .git path return null/empty (never the on-disk bytes) | deferred | Requires the unported LocalContentStore read, stat and list paths. |
| test/.../filesystem/LocalContentStoreTest.kt | createExclusive rejects exactly the segment names scan skips (_folder.yaml, dotfile, ignore glob) | deferred | Requires the unported LocalContentStore createExclusive (fs-store-write); CreateGates is ported. Direct gate rejections for the same three kinds of name (sidecar, dotfile, ignore glob; different spellings) run in `create_gates::tests::gates_reject_with_exact_text_and_leave_missing_parents_untouched`. _folder.yaml is not an IgnoreRules responsibility. |
| test/.../filesystem/LocalContentPolicyTest.kt | file eligibility independently enforces configured and legacy ancestor exclusions | `local_content_policy::tests::file_eligibility_independently_enforces_configured_and_legacy_ancestor_exclusions` | Ported with localContentPathPolicy; see the content policy section below. |
| test/.../filesystem/FileWatcherTest.kt | a legacy ignore glob matching the empty relative path does not skip the root registration | deferred | Requires the unported FileWatcher registration harness. The matcher corpus separately pins that * matches the empty path. |
| nativeTest/.../objectstore/S3WireKeyTreePathTest.kt | a dot-prefixed segment is ineligible - skipped by the funnel, never admitted | deferred | Requires the unported MirrorKeyFunnel adapter to exercise the real funnel. |
| test/.../objectstore/ObjectListReadCompletenessTest.kt | should retire prior pages while excluding assets and ignored or metadata descendants | deferred | Requires the unported ObjectContentStore poll path and ObjectAbsenceWorld harness. Its `.hidden.md` exclusion from the listed manifest is IgnoreRules.isIgnored's dot rule, reached through MirrorKeyFunnel. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | watching a temp tree sees a touched file and would schedule a rebuild | deferred | Requires the unported LocalContentStore and FileWatcher, as assigned by the implementation plan. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | pre-close service failure stops the real poll worker after a held callback returns | deferred | Requires the unported FileWatcher lifecycle and native watcher harness. IgnoreRules is only a fixture value. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | real partial registration callback failure closes the raw WatchService | deferred | Requires the unported FileWatcher registration and cleanup harness. IgnoreRules is only a fixture value. |
| nativeTest/.../filesystem/FileWatcherNativeTest.kt | native watcher close joins a held real callback worker | deferred | Requires the unported LocalContentStore and FileWatcher lifecycle harness. |
| nativeTest/.../filesystem/MultiWatcherNativeTest.kt | a fixed permission returns the tree to WHOLE with NO restart - and the converging pass keeps running meanwhile | not applicable | IgnoreRules is only a fixture value; the assertions concern watcher coverage recovery. |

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
| DataDirLockTest.kt | should close the real channel when tryLock fails with an Error | not applicable | JVM Error injection seam is excluded. Rust propagates `io::Error` and File ownership closes on acquisition failure. |
| DataDirLockTest.kt | should preserve an Error when closing the real failed-acquisition channel also throws | not applicable | JVM Error identity and suppressed cleanup exception seam is excluded. File Drop cannot throw or report close errors. |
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
Those caller adapters retain their existing policies when ported. This module's `io::Error` carries no path. Kotlin's
exception names the marker for an open failure (read-only marker: `java.nio.file.AccessDeniedException:
<DATA_DIR>/plainbase.lock`) and the directory being created for a create failure (`FileSystemException:
<path>: Not a directory`, `FileAlreadyExistsException: <path>`), while Rust's reads `Permission denied (os error 13)`.
Caller adapters add the DATA_DIR or marker path where Kotlin's printed or logged exception showed it. Explicit release
reports unlock errors; safe File
destruction cannot report close errors. Drop ignores cleanup errors and never panics.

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
| LocalContentPolicyTest.kt | production policy and store exclude a physical DATA_DIR through a symlinked root | deferred | RootStoreFactory and LocalContentStore read/write implementation are unported. Physical policy mapping separately covered by `physical_alias_exclusions_keep_declared_spelling_and_missing_tails`; full integration remains with RootStoreFactory. |
| nativeTest/LocalContentPolicyNativeTest.kt | jdk glob semantics are preserved for immediate and top-level files | `local_content_policy::tests::jdk_glob_semantics_are_preserved_for_immediate_and_top_level_files` | Same includes and three paths; cargo test executes native machine code. |
| nativeTest/LocalContentPolicyNativeTest.kt | bounded traversal keeps an eligible parent but prunes beyond the file boundary | `local_content_policy::tests::bounded_traversal_keeps_an_eligible_parent_but_prunes_beyond_the_file_boundary` | Same includes and six decisions. |
| CreateGatesTest.kt | resolveParent reports the existing prefix + missing tail without creating anything | `create_gates::tests::resolve_parent_reports_the_existing_prefix_missing_tail_without_creating_anything` | Same a/b/c/page.md tree, existing a, missing b/c, and no directory creation. |
| CreateGatesTest.kt | an unavailable root is deferred to the store root-loss classifier | `create_gates::tests::an_unavailable_root_is_deferred_to_the_store_root_loss_classifier` | Same absent-root gate result and absence after the call. |
| CreateGatesTest.kt | a rejected create with missing parents leaves no directories behind (the gates never mutate) | deferred | Needs LocalContentStore.createExclusive, assigned to fs-store-write. Direct gate no-side-effect assertions added separately. |
| CreateGatesTest.kt | a case alias of an excluded existing parent is rejected before mutation on case-insensitive filesystems | deferred | Needs LocalContentStore.createExclusive, assigned to fs-store-write. Direct gate alias check added separately and executes only when the filesystem provides the alias. |
| CreateGatesTest.kt | a parent segment occupied by a FILE reports occupiedByFile; end-to-end the create refuses with nothing written | deferred | Full row needs LocalContentStore.createExclusive, assigned to fs-store-write. The direct occupiedByFile and unchanged-file assertions run in `gates_reject_with_exact_text_and_leave_missing_parents_untouched`. |
| CreateGatesTest.kt | a bounded include rejects directory access beyond its root-file boundary | deferred | Full row needs LocalContentStore.createExclusive, assigned to fs-store-write. Direct directory/file gate assertions added separately. |

The four deferred CreateGates rows contain five createExclusive call sites. No assigned Kotlin row is not applicable.
The thirteen LocalContentPolicy domain-ledger deferrals that can run without a store are discharged here, and their rows
in `ledger/domain/content.md` (and the reserved-directory row in `ledger/domain/discussion.md`) point to these tests; the
combined RootStoreFactory row remains deferred.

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
Undecodable-name behavior follows the agreed filesystem adaptation: skip non-UTF-8 candidates rather than creating
lossy aliases. APFS refuses such names at creation, so the actual invalid-byte fixture is Linux-only. NFC collision
winner assertions with both forms run only when the volume permits both raw spellings. The case-alias assertion runs
only on case-insensitive volumes. Real mid-walk unmount/permission revocation and a symlink swap timed between stat
and canonicalization were not induced; the code retains per-entry IO errors and fail-closed canonical containment.

Validation mutation: filtering out the symlink-ancestor rejection let alias/page.md pass through an in-root directory
link. `create_gates::tests::symlinked_parent_is_rejected_even_when_it_points_inside_the_root` went red with actual None
and the exact symlink rejection expected. Restored by editing; the same test then passed.
