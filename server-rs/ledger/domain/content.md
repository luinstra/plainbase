# Ledger: plainbase-domain, package `content`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/content/<file>.rs`, written as `<file>::<test>`.

Ported in this unit: `ContentEntry`, `ContentRoot`, `ContentPathPolicy`, `DiagramAsset`, `FolderMeta`, `Nfc`, `PercentCoding`,
`RawByteOrder`, `ScanResult`, `TreePath`. `ContentStore` was ported later, in round 6 U1a (its section at the end).

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/content/TreePathTest.kt | valid relative path constructs | tree_path::valid_relative_path_constructs | |
| domain/content/TreePathTest.kt | dot-dot segment cannot be constructed | tree_path::dot_dot_segment_cannot_be_constructed | |
| domain/content/TreePathTest.kt | single-dot segment cannot be constructed | tree_path::single_dot_segment_cannot_be_constructed | |
| domain/content/TreePathTest.kt | absolute path cannot be constructed | tree_path::absolute_path_cannot_be_constructed | |
| domain/content/TreePathTest.kt | empty path cannot be constructed | tree_path::empty_path_cannot_be_constructed | |
| domain/content/TreePathTest.kt | empty interior segment cannot be constructed | tree_path::empty_interior_segment_cannot_be_constructed | |
| domain/content/TreePathTest.kt | require throws on invalid input | tree_path::require_throws_on_invalid_input | `require` returns `Err(TreePathError::InvalidPath)` instead of throwing; the test also checks the Kotlin message |
| domain/content/TreePathTest.kt | segments are NFC-normalized at construction | tree_path::segments_are_nfc_normalized_at_construction | |
| domain/content/TreePathTest.kt | parent and resolveChild compose | tree_path::parent_and_resolve_child_compose | |
| domain/content/TreePathTest.kt | resolveChild rejects traversal segments | tree_path::resolve_child_rejects_traversal_segments | `resolve_child` returns `Err(TreePathError::InvalidSegment)` instead of throwing; the test also checks the Kotlin message |
| domain/content/TreePathTest.kt | equality is value-based and NFC-insensitive to input form | tree_path::equality_is_value_based_and_nfc_insensitive_to_input_form | Hash equality checked with `DefaultHasher` |
| domain/content/PercentCodingTest.kt | decode happens exactly once - double-encoded dot stays literal | percent_coding::decode_happens_exactly_once_double_encoded_dot_stays_literal | |
| domain/content/PercentCodingTest.kt | row 26 - double-encoded traversal decodes to a literal directory name, never re-decoded | percent_coding::row_26_double_encoded_traversal_decodes_to_a_literal_directory_name_never_re_decoded | |
| domain/content/PercentCodingTest.kt | row 27 - single-encoded traversal decodes to literal dot-dot segments | percent_coding::row_27_single_encoded_traversal_decodes_to_literal_dot_dot_segments | |
| domain/content/PercentCodingTest.kt | row 25 - encoded slash uppercase is rejected | percent_coding::row_25_encoded_slash_uppercase_is_rejected | |
| domain/content/PercentCodingTest.kt | encoded slash lowercase is rejected | percent_coding::encoded_slash_lowercase_is_rejected | |
| domain/content/PercentCodingTest.kt | row 29 - lone high byte is invalid strict UTF-8 | percent_coding::row_29_lone_high_byte_is_invalid_strict_utf8 | |
| domain/content/PercentCodingTest.kt | valid two-byte UTF-8 decodes | percent_coding::valid_two_byte_utf8_decodes | |
| domain/content/PercentCodingTest.kt | truncated multibyte sequence is invalid UTF-8 | percent_coding::truncated_multibyte_sequence_is_invalid_utf8 | |
| domain/content/PercentCodingTest.kt | non-hex escape is malformed | percent_coding::non_hex_escape_is_malformed | |
| domain/content/PercentCodingTest.kt | trailing percent is malformed | percent_coding::trailing_percent_is_malformed | |
| domain/content/PercentCodingTest.kt | one-char-after-percent is malformed | percent_coding::one_char_after_percent_is_malformed | |
| domain/content/PercentCodingTest.kt | plus is a literal byte, never a space | percent_coding::plus_is_a_literal_byte_never_a_space | |
| domain/content/PercentCodingTest.kt | encoded space decodes to a space | percent_coding::encoded_space_decodes_to_a_space | |
| domain/content/PercentCodingTest.kt | row 28 - encoded hash decodes to a literal hash in the path | percent_coding::row_28_encoded_hash_decodes_to_a_literal_hash_in_the_path | |
| domain/content/PercentCodingTest.kt | decode strictly precedes NFC normalization | percent_coding::decode_strictly_precedes_nfc_normalization | |
| domain/content/PercentCodingTest.kt | encodeSegment percent-encodes unicode and reserved bytes | percent_coding::encode_segment_percent_encodes_unicode_and_reserved_bytes | |
| domain/content/PercentCodingTest.kt | encodeSegment leaves unreserved characters alone | percent_coding::encode_segment_leaves_unreserved_characters_alone | |
| domain/content/PercentCodingTest.kt | encodeSegment encodes a slash | percent_coding::encode_segment_encodes_a_slash | |
| domain/content/PercentCodingTest.kt | encodePath preserves separators and encodes segments | percent_coding::encode_path_preserves_separators_and_encodes_segments | |
| domain/content/PercentCodingTest.kt | encode then decode round-trips a unicode segment | percent_coding::encode_then_decode_round_trips_a_unicode_segment | |
| domain/content/PercentCodingTest.kt | a raw supplementary character decodes intact - surrogate pair is not split | percent_coding::a_raw_supplementary_character_decodes_intact_surrogate_pair_is_not_split | |
| domain/content/PercentCodingTest.kt | percent-encoded and raw forms of a supplementary character decode identically | percent_coding::percent_encoded_and_raw_forms_of_a_supplementary_character_decode_identically | |
| domain/content/PercentCodingTest.kt | encodeSegment encodes a supplementary character as its four UTF-8 bytes | percent_coding::encode_segment_encodes_a_supplementary_character_as_its_four_utf8_bytes | |
| domain/content/PercentCodingTest.kt | encode then decode round-trips a supplementary character | percent_coding::encode_then_decode_round_trips_a_supplementary_character | |
| domain/content/PercentCodingTest.kt | an unpaired surrogate in literal input is rejected as invalid UTF-8 | not applicable | The input `"a\ud83cb"` cannot be built: a Rust `&str` cannot hold an unpaired surrogate, so the Kotlin literal-run INVALID_UTF8 arm has no Rust counterpart. Such input is refused where text enters the server (UTF-8 or JSON decoding), not here |
| domain/content/NfcTest.kt | NFD maps to NFC | nfc::nfd_maps_to_nfc | |
| domain/content/NfcTest.kt | normalize is idempotent | nfc::normalize_is_idempotent | |
| domain/content/NfcTest.kt | already-NFC text is unchanged | nfc::already_nfc_text_is_unchanged | |
| domain/content/NfcTest.kt | isNormalized distinguishes NFC from NFD | nfc::is_normalized_distinguishes_nfc_from_nfd | |
| domain/content/NfcTest.kt | combining mark with no precomposed form is NFC-stable | nfc::combining_mark_with_no_precomposed_form_is_nfc_stable | |
| domain/content/NfcTest.kt | ascii is untouched | nfc::ascii_is_untouched | |
| domain/content/FolderMetaTest.kt | parses the four known keys | folder_meta::parses_the_four_known_keys | Input is the Kotlin raw string after `trimIndent()` |
| domain/content/FolderMetaTest.kt | missing keys default to null | folder_meta::missing_keys_default_to_null | |
| domain/content/FolderMetaTest.kt | strips matching surrounding quotes from values | folder_meta::strips_matching_surrounding_quotes_from_values | |
| domain/content/FolderMetaTest.kt | a blank description collapses to null | folder_meta::a_blank_description_collapses_to_null | |
| domain/content/FolderMetaTest.kt | ignores unknown keys without throwing | folder_meta::ignores_unknown_keys_without_throwing | |
| domain/content/FolderMetaTest.kt | ignores blank lines and comments | folder_meta::ignores_blank_lines_and_comments | |
| domain/content/FolderMetaTest.kt | non-integer order is treated as absent | folder_meta::non_integer_order_is_treated_as_absent | |
| domain/content/FolderMetaTest.kt | a slug round-trips through the model | folder_meta::a_slug_round_trips_through_the_model | |
| domain/content/ContentRootTest.kt | relative dot-dot resolves into a sibling directory | content_root::relative_dot_dot_resolves_into_a_sibling_directory | |
| domain/content/ContentRootTest.kt | relative same-dir resolves | content_root::relative_same_dir_resolves | |
| domain/content/ContentRootTest.kt | leading slash resolves against the root, ignoring baseDir | content_root::leading_slash_resolves_against_the_root_ignoring_base_dir | |
| domain/content/ContentRootTest.kt | dot-dot above the root escapes | content_root::dot_dot_above_the_root_escapes | |
| domain/content/ContentRootTest.kt | dot-dot from root escapes immediately | content_root::dot_dot_from_root_escapes_immediately | |
| domain/content/ContentRootTest.kt | absolute dot-dot escape is caught | content_root::absolute_dot_dot_escape_is_caught | |
| domain/content/ContentRootTest.kt | row 27 - decoded literal dot-dot escapes just like raw dot-dot | content_root::row_27_decoded_literal_dot_dot_escapes_just_like_raw_dot_dot | |
| domain/content/ContentRootTest.kt | row 26 - double-decoded literal directory name does NOT traverse | content_root::row_26_double_decoded_literal_directory_name_does_not_traverse | |
| domain/content/ContentRootTest.kt | resolution to the root yields Root | content_root::resolution_to_the_root_yields_root | |
| domain/content/ContentRootTest.kt | interior dot-dot collapses lexically | content_root::interior_dot_dot_collapses_lexically | |
| domain/content/ContentRootTest.kt | trailing and double slashes are collapsed | content_root::trailing_and_double_slashes_are_collapsed | |
| domain/content/ContentRootTest.kt | contains is true for a contained relative path | content_root::contains_is_true_for_a_contained_relative_path | |
| domain/content/ContentRootTest.kt | resolution NFC-normalizes surviving segments | content_root::resolution_nfc_normalizes_surviving_segments | |
| frameworks/filesystem/LocalContentStoreTest.kt | RawByteOrder compares filename bytes as UNSIGNED - the B3/A4 winner rule | raw_byte_order::raw_byte_order_compares_filename_bytes_as_unsigned_the_b3_a4_winner_rule | Pure `RawByteOrder` test that lives in another package's file |
| frameworks/filesystem/LocalContentStoreTest.kt | the guides _folder.yaml yields (title=Guides, order=1, slug=null) | plainbase-fs `local_content_store::read_tests::the_guides_folder_yaml_yields_title_guides_order_1_slug_null` | ported in plainbase-fs through `LocalContentStore::scan`; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | a runtime _folder.yaml with a slug parses and round-trips | plainbase-fs `local_content_store::read_tests::a_runtime_folder_yaml_with_a_slug_parses_and_round_trips` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | a non-UTF-8 _folder.yaml is tolerated: scan completes and the folder meta is null | plainbase-fs `local_content_store::read_tests::a_non_utf_8_folder_yaml_is_tolerated_scan_completes_and_the_folder_meta_is_null` | ported in plainbase-fs; the UTF-8 decision is the adapter's, not `FolderMeta`'s; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | an NFD-named file scans to an NFC TreePath and reads back via the retained raw name | plainbase-fs `local_content_store::read_tests::an_nfd_named_file_scans_to_an_nfc_tree_path_and_reads_back_via_the_retained_raw_name` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | NFD and NFC byte-forms colliding: byte-order winner indexed, content served, issue recorded | plainbase-fs `local_content_store::read_tests::nfd_and_nfc_byte_forms_colliding_byte_order_winner_indexed_content_served_issue_recorded` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | a file whose name contains a legal control char (tab) scans without throwing the rebuild | plainbase-fs `local_content_store::read_tests::a_file_whose_name_contains_a_legal_control_char_tab_scans_without_throwing_the_rebuild` | ported in plainbase-fs; the `TreePath` half is pinned by tree_path::nul_is_refused_but_other_control_characters_are_legal_segments; see `ledger/fs/filesystem.md` |

Other test files use these types only as fixtures or helpers (`TreePath` appears in 198 test files, `Nfc.normalize`
in render, service and spike tests, `ScanResult` and `ScanIssue.PathCollision` in service tests, `FolderMeta` in
`CanonicalUrlBuilderTest`, `PercentCoding` in `FakeObjectStore` and `FixtureIndexStub`). Their subject is another
unit, so their rows belong to that unit's ledger.

Rust tests with no Kotlin counterpart, pinning behavior read from the Kotlin source:
`tree_path::nul_is_refused_but_other_control_characters_are_legal_segments`,
`tree_path::child_of_resolves_under_a_parent_or_parses_a_whole_top_level_path`,
`tree_path::resolve_child_normalizes_the_new_segment_and_display_is_the_value`,
`content_root::a_nul_in_a_surviving_segment_is_outside`,
`content_root::only_one_leading_slash_is_stripped_and_the_rest_collapse`,
`percent_coding::the_first_failure_in_scan_order_wins_and_utf8_is_checked_last`,
`percent_coding::allow_encoded_slash_decodes_slashes_and_keeps_every_other_rule`,
`percent_coding::decode_errors_display_as_the_kotlin_enum_names`, `percent_coding::encode_path_keeps_empty_segments`,
`nfc::decompose_inverts_a_precomposed_character`, `nfc::normalization_matches_the_jdk_on_unicode_16` (a table of
JDK 25 `java.text.Normalizer` results; the full differential lives outside the repository),
`folder_meta::order_accepts_what_kotlin_to_int_or_null_accepts`,
`kt::tests::every_bmp_decimal_digit_matches_an_independent_icu_oracle` (all valid BMP scalars, independent ICU Nd run
offsets and complete ten-digit runs; seen red at U+0660 after shifting that run's start by one, then restored green),
`folder_meta::a_bad_order_keeps_an_earlier_good_one_and_later_keys_win`,
`folder_meta::lines_split_on_a_bare_cr_and_trim_uses_the_kotlin_whitespace_set`,
`folder_meta::key_and_value_split_at_the_first_colon_and_quotes_need_two_units`,
`raw_byte_order::a_proper_prefix_sorts_first_and_supplementary_characters_sort_by_bytes`,
`content_entry::a_folder_defaults_its_raw_name_to_the_path_name_and_entries_expose_their_path`.

## ContentPathPolicy and DiagramAsset

No Kotlin test exercises `ContentPathPolicy` or `DiagramAsset` alone, so no Kotlin test is ported here. The rows below
are the tests whose assertions read a policy decision (`allowsFile`, `mayTraverse`, `allowsMetadata`) built by a policy
constructor, or a `DiagramAsset` URL or classification. `ContentPathPolicy.ALL` is `ContentPathPolicy::all()`, one
process-wide instance, so the identity assertion has a Rust counterpart.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/filesystem/LocalContentPolicyTest.kt | wildcard exclude prefixes do not prune unrelated traversal | plainbase-fs `local_content_policy::tests::wildcard_exclude_prefixes_do_not_prune_unrelated_traversal` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | file eligibility independently enforces configured and legacy ancestor exclusions | plainbase-fs `local_content_policy::tests::file_eligibility_independently_enforces_configured_and_legacy_ancestor_exclusions` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | literal subtree optimization prunes traversal without changing JDK file-match semantics | plainbase-fs `local_content_policy::tests::literal_subtree_optimization_prunes_traversal_without_changing_jdk_file_match_semantics` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | a non-recursive include prunes child-directory traversal while retaining root files | plainbase-fs `local_content_policy::tests::a_non_recursive_include_prunes_child_directory_traversal_while_retaining_root_files` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | bounded includes keep JDK file matching and only their needed ancestors | plainbase-fs `local_content_policy::tests::bounded_includes_keep_jdk_file_matching_and_only_their_needed_ancestors` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | degenerate admitted globs retain their existing prefix semantics | plainbase-fs `local_content_policy::tests::degenerate_admitted_globs_retain_their_existing_prefix_semantics` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | hidden authorization requires the full literal prefix through the hidden segment | plainbase-fs `local_content_policy::tests::hidden_authorization_requires_the_full_literal_prefix_through_the_hidden_segment` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | the reserved directory is never content even when an include names it | plainbase-fs `local_content_policy::tests::the_reserved_directory_is_never_content_even_when_an_include_names_it` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | metadata follows folder reachability but honors an explicit sidecar exclusion | plainbase-fs `local_content_policy::tests::metadata_follows_folder_reachability_but_honors_an_explicit_sidecar_exclusion` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | shared policy construction excludes a DATA_DIR nested under the local root | plainbase-fs `local_content_policy::tests::shared_policy_construction_excludes_a_data_dir_nested_under_the_local_root` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | shared policy construction maps an object primary to ALL | plainbase-fs `local_content_policy::tests::shared_policy_construction_maps_an_object_primary_to_all` | ported in plainbase-fs; the identity is `Arc::ptr_eq` with `ContentPathPolicy::all()`; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentPolicyTest.kt | production policy and store exclude a physical DATA_DIR through a symlinked root | plainbase-testkit `local_content_policy_factory::production_policy_and_store_exclude_a_physical_data_dir_through_a_symlinked_root` | ported over the production policy and `RootStoreFactory::local`, asserting `mayTraverse`, `allowsFile` and every store outcome; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalContentPolicyNativeTest.kt | jdk glob semantics are preserved for immediate and top-level files | plainbase-fs `local_content_policy::tests::jdk_glob_semantics_are_preserved_for_immediate_and_top_level_files` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| nativeTest/frameworks/filesystem/LocalContentPolicyNativeTest.kt | bounded traversal keeps an eligible parent but prunes beyond the file boundary | plainbase-fs `local_content_policy::tests::bounded_traversal_keeps_an_eligible_parent_but_prunes_beyond_the_file_boundary` | ported in plainbase-fs; see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | a DATA_DIR spelled through a root alias is excluded from a physical root | plainbase-fs `local_content_store::write::tests::a_data_dir_spelled_through_a_root_alias_is_excluded_from_a_physical_root` | ported in plainbase-fs with its create refusal. Asserts `allowsFile` on the policy it builds (:155); see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | a prospective DATA_DIR through an alias is excluded before it exists | plainbase-fs `local_content_store::write::tests::a_prospective_data_dir_through_an_alias_is_excluded_before_it_exists` | ported in plainbase-fs with its create refusal. Asserts `mayTraverse` and `allowsFile` (:183-184); see `ledger/fs/filesystem.md` |
| frameworks/filesystem/LocalContentStoreTest.kt | alias-equivalent and physical ancestor exclusions remain no-ops | plainbase-fs `local_content_store::write::tests::alias_equivalent_and_physical_ancestor_exclusions_remain_no_ops` | ported in plainbase-fs. Asserts `allowsFile` (:1179); see `ledger/fs/filesystem.md` |
| frameworks/config/RootsConfigTest.kt | reserved directory excludes and near names are legal | plainbase-testkit `config_roots::reserved_directory_excludes_and_near_names_are_legal` | Ported over the real disk loader. Asserts `allowsFile` on the policy `local_content_path_policy` compiles from the loaded root. Also a row in `ledger/config/config.md`. |
| frameworks/config/RootsConfigTest.kt | brace and bracket globs load and never expose the reserved directory | plainbase-testkit `config_roots::brace_and_bracket_globs_load_and_never_expose_the_reserved_directory` | Ported over the real disk loader. Asserts `allowsFile` on the policy `local_content_path_policy` compiles from the loaded root. Also a row in `ledger/config/config.md`. |
| domain/service/TreeBuilderTest.kt | lowercase mmd files are typed leaves, retain exact source paths, and do not affect pageCount | `index_assembly::lowercase_mmd_files_are_typed_leaves_retain_exact_source_paths_and_do_not_affect_page_count` | Rebuilds the same three files and checks the sole diagram's fields, bytes read through its path and the direct Markdown page count. |
| domain/service/LinkResolutionGoldenTest.kt | ordinary mmd links browse while image mmd links fetch guarded source bytes | service/link_resolver::ordinary_mmd_links_browse_while_image_mmd_links_fetch_guarded_source_bytes | Ported with `LinkResolver` (`ledger/domain/service.md`). Asserts the browse URL that `DiagramAsset::browser_url` builds (the fixture stub's display URL for a browser-addressable `.mmd`) and, for an image, the stub's own `/assets/...` URL |
| frameworks/ktor/RestRedirectTest.kt | a valid rooted mmd address returns the shell while source bytes stay on the guarded asset route | `rest_redirect::a_valid_rooted_mmd_address_returns_the_shell_while_source_bytes_stay_on_the_guarded_asset_route` | The rooted diagram returns the same shell text as `/docs`. A missing diagram under that root also gets 200. An unknown root and an encoded slash yield 404. The asset response text preserves the original CRLF source. |
| frameworks/ktor/RestRedirectTest.kt | the diagram browser arm follows the shared decode-once path corpus | `rest_redirect::the_diagram_browser_arm_follows_the_shared_decode_once_path_corpus` | Ports 14 of 15 inputs, covering NFC, one decode, root membership and invalid paths. The `%ZZ` assertion is unportable because the Ktor client throws `URLDecodeException` before dispatch and the Rust harness has no equivalent client-side exception. The separate Rust-only `rest_redirect::rust_only_malformed_browse_escape_returns_invalid_path` test checks the server's 400 `invalid_path` response. |
| frameworks/ktor/ProposalContentPolicyTest.kt | standalone Mermaid files are refused by both proposal and direct create guards | `guard_policy::standalone_mermaid_files_are_refused_by_both_proposal_and_direct_create_guards` | Both the guarded propose and the direct create refuse the standalone `.mmd` path through `DiagramAsset::is_standalone`; no proposal row is stored and no file is written. |
| frameworks/ktor/ShellCachePolicyTest.kt | $path serves a shell with exactly one no-cache and no validators | `shell_cache_policy::path_serves_a_shell_with_exactly_one_no_cache_and_no_validators` | All 13 original paths return their expected status, parsed HTML media type with UTF-8, exactly one `no-cache` value, no validators, and the shell security headers. `/browse/docs/x.mmd` returns 200 and the diagram path with an encoded backslash returns 404. |

Left out: a test that uses a policy as configured input to a different subject. Their assertions are on the subject's
output (store scans and gates, proposal states, MCP and REST answers, index membership, watcher events), not on a
policy decision: `frameworks/filesystem/LocalContentStoreTest.kt` (the other tests in it),
`nativeTest/frameworks/filesystem/LocalContentStorePolicyNativeTest.kt`, `frameworks/filesystem/CreateGatesTest.kt`,
`frameworks/filesystem/FileWatcherTest.kt`, `frameworks/ktor/ProposalContentPolicyTest.kt` (the other tests in it),
`frameworks/mcp/McpRootPinTest.kt`, `domain/service/IndexContentPolicyTest.kt`, and the tests that pass
`ContentPathPolicy.ALL` or a `create` policy to the subject in `domain/service/` (AdoptionPassTest, GitAbsenceConvergenceTest,
WritePipelineReconcileTest, DiscussionPageResolverTest, SearchIndexerTest, SearchServiceTest, AbsenceClassifierTest),
`frameworks/runtime/IndexRuntimeFactoryTest.kt`, `frameworks/cli/LostDataDirRecoveryTest.kt` and `frameworks/discussion/`
(DiscussionWireGoldenTest, DiscussionPageSupplierCacheTest, DiscussionHeapProbeTest). The helpers
`domain/service/AbsenceWorld.kt`, `domain/service/IndexHarness.kt`, `frameworks/ktor/RestHarness.kt`,
`domain/service/ContentPolicyTestConstructors.kt`, `nativeTest/domain/service/ContentPolicyNativeTestSupport.kt`,
`frameworks/mcp/McpHarness.kt` and `frameworks/mcp/McpSurfaceTest.kt` build policies as fixtures.

Rust-only tests in this section (no Kotlin counterpart, pinning behavior read from the Kotlin source; the compiled Kotlin
`ContentPathPolicy` and `DiagramAsset` give the same answers and URLs on the same paths):
`content_path_policy::tests::legacy_hides_git_and_dot_segments_from_files_traversal_and_metadata`,
`content_path_policy::tests::all_is_one_shared_instance_that_admits_everything`,
`content_path_policy::tests::the_shared_all_policy_can_sit_in_a_root_map_with_its_identity`,
`content_path_policy::tests::map_lookups_fail_closed_for_an_unregistered_root`,
`diagram_asset::tests::standalone_is_a_lowercase_mmd_suffix_and_a_backslash_is_not_browser_addressable`,
`diagram_asset::tests::urls_use_the_server_segments_and_percent_encode_the_path`.

## Round 6 U1a

This unit ports `ContentStore.kt` (`content_store.rs`): the `ContentStore` port, `WatchCallbacks`, `WatchHandle`,
`WatchCoverage`, `StoreRead`, `ContentRead`, `CasResult`, `CreateResult` and `ContentStat`.

No Kotlin test has the port's own types as its subject, so no Kotlin test is ported here and none gets a row: no file under
`server/src/test/kotlin/com/plainbase/domain/content/` names them. About 140 test files elsewhere do. Each tests an adapter
(`LocalContentStore`, `ObjectContentStore`, `FileWatcher`, `CreateGates`), a service that consumes the port (`WritePipeline`,
`IndexBuilder`, `IndexSourceReader`, `AdoptionPass`, `ProposalService`, `DiscussionWriter`, `AnchorPrecompute`,
`AbsenceClassifier`), a route or a wiring module, and its rows belong to that subject's ledger. The `AbsenceClassifier`
rows are in `service.md` under "Round 6 U1a". Reproduce the list with:

```text
rg -l "ContentStore|StoreRead|ContentRead|CasResult|CreateResult|ContentStat|WatchCoverage" server/src/test/kotlin server/src/nativeTest/kotlin
```

Rust-only tests (no Kotlin counterpart, pinning rules read from ContentStore.kt):

- `content_store::tests::a_positional_unreadable_says_nothing_landed`: `CasResult::unreadable` and
  `CreateResult::unreadable` keep Kotlin's `targetMutated = false` default (:336, :372)
- `content_store::tests::bytes_results_are_equal_by_content`: the hand-written `Bytes` equality (:252, :286)
- `content_store::tests::the_companion_names_the_overflow_path_and_the_close_forecast` (:214, :220)
- `content_store::tests::watch_callbacks_default_everything_but_on_change_to_a_no_op` (:207-209)
- `content_store::tests::the_port_and_the_watch_handle_are_object_safe`

The shared `FakeContentStore` lives in `service/absence_classifier.rs`'s tests module (see `service.md`), because
`content_store` is private to `content` and the units that reuse it are in `service`.

## Rust-only epoch millisecond conversion

- `kt::tests::epoch_millis_floors_fractional_milliseconds_before_1970` checks that 1 ns and 1 ms plus 1 ns before
  the Unix epoch floor to -1 and -2 ms. Truncating toward zero returned 0 and -1 before the floor was restored.

## Rust-only error chain text

- `kt::tests::error_chain_prints_a_link_that_repeats_its_parent_once_and_every_distinct_link` checks `kt::error_chain`,
  the shared cause-chain printer the log lines of domain, store, lifecycle, config, git, guard, fs and cli call: a
  three-link run of one text prints once, distinct links all print, a distinct cause below one or two repeated runs
  still prints (`A -> A -> B` gives `A: B`), and a text that returns below a different link prints again, because only
  the parent counts. Without the repeat rule the run printed three times; comparing each link with the head instead
  dropped the returning link; stopping at the first repeat dropped `SQLITE_BUSY` below the `database is locked` run. The JVM logged a git command failure once because it was one
  throwable (`GitCommandException` extends `HistoryCommandException`); the Rust port error keeps the adapter error as
  its `source()` under the same text, which the diff route still downcasts for its 404.
