# Ledger: http/ktor/routes

One row per Kotlin test that exercises these files. An em dash in a Kotlin test name is written as a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| TypedCreateUnicodeNativeTest.kt | typed metadata rejects forbidden Unicode while paired surrogates survive UTF-8 composition | `routes::create_document_composer::tests::typed_metadata_rejects_forbidden_unicode_while_paired_surrogates_survive_utf_8_composition` | ported, same 32 validator/composer inputs including malformed surrogate sequences; exact expected bytes from the actual Kotlin JVM oracle |
| TypedCreateUnicodeNativeTest.kt | legacy null type composition keeps its exact bytes natively | `routes::create_document_composer::tests::legacy_null_type_composition_keeps_its_exact_bytes_natively` | ported, same ID/title/body and bytes; Rust supplies explicit None for Kotlin's omitted or null type; executed as Rust tests, not in a Kotlin native image |
| MarkdownNegotiationTest.kt | should resolve missing | `markdown_negotiation::should_resolve_missing` | No Accept fields preserve each default. |
| MarkdownNegotiationTest.kt | should resolve wildcard only | `markdown_negotiation::should_resolve_wildcard_only` | The broad wildcard preserves each default. |
| MarkdownNegotiationTest.kt | should resolve text wildcard does not enable markdown | `markdown_negotiation::should_resolve_text_wildcard_does_not_enable_markdown` | The text wildcard and lower-quality JSON range preserve each default. |
| MarkdownNegotiationTest.kt | should resolve standalone text wildcard stays the default | `markdown_negotiation::should_resolve_standalone_text_wildcard_stays_the_default` | A standalone text wildcard preserves each default. |
| MarkdownNegotiationTest.kt | should resolve markdown alone | `markdown_negotiation::should_resolve_markdown_alone` | The explicit Markdown offer wins from either default. |
| MarkdownNegotiationTest.kt | should resolve markdown and default tie | `markdown_negotiation::should_resolve_markdown_and_default_tie` | The equal-quality JSON offer keeps JSON as its default, while Markdown wins from the HTML default. |
| MarkdownNegotiationTest.kt | should resolve markdown beats lower quality default | `markdown_negotiation::should_resolve_markdown_beats_lower_quality_default` | The higher-quality Markdown offer wins from either default. |
| MarkdownNegotiationTest.kt | should resolve zero markdown cannot use a wildcard | `markdown_negotiation::should_resolve_zero_markdown_cannot_use_a_wildcard` | The zero-quality Markdown offer alongside a broad wildcard preserves each default. |
| MarkdownNegotiationTest.kt | should resolve specific markdown beats a zero JSON default and broad wildcard | `markdown_negotiation::should_resolve_specific_markdown_beats_a_zero_json_default_and_broad_wildcard` | The specific JSON range has zero quality, so Markdown wins from the JSON default. The wildcard keeps HTML. |
| MarkdownNegotiationTest.kt | should resolve unsupported markdown charset | `markdown_negotiation::should_resolve_unsupported_markdown_charset` | The ISO-8859-1 Markdown offer preserves each default. |
| MarkdownNegotiationTest.kt | should resolve unsupported markdown parameter is ineligible | `markdown_negotiation::should_resolve_unsupported_markdown_parameter_is_ineligible` | The Markdown offer with `profile=plain` preserves each default. |
| MarkdownNegotiationTest.kt | should resolve invalid quality is ineligible | `markdown_negotiation::should_resolve_invalid_quality_is_ineligible` | The Markdown offer with `q=wat` preserves each default. |
| MarkdownNegotiationTest.kt | should resolve out-of-range quality is ineligible | `markdown_negotiation::should_resolve_out_of_range_quality_is_ineligible` | The Markdown offer with `q=1.1` preserves each default. |
| MarkdownNegotiationTest.kt | should resolve excess precision is ineligible | `markdown_negotiation::should_resolve_excess_precision_is_ineligible` | The Markdown offer with `q=0.1234` preserves each default. |
| MarkdownNegotiationTest.kt | should resolve uppercase quality name works | `markdown_negotiation::should_resolve_uppercase_quality_name_works` | `Q=0.8` beats the lower-quality JSON range and selects Markdown from either default. |
| MarkdownNegotiationTest.kt | should resolve uppercase zero quality vetoes markdown | `markdown_negotiation::should_resolve_uppercase_zero_quality_vetoes_markdown` | `Q=0.` with a broad wildcard preserves each default. |
| MarkdownNegotiationTest.kt | should resolve zero and one with empty decimal work | `markdown_negotiation::should_resolve_zero_and_one_with_empty_decimal_work` | The Markdown offer with `q=1.` wins from either default. |
| MarkdownNegotiationTest.kt | should resolve mixed quality names duplicate is ineligible | `markdown_negotiation::should_resolve_mixed_quality_names_duplicate_is_ineligible` | The Markdown range with both `q` and `Q` is ineligible, preserving each default. |
| MarkdownNegotiationTest.kt | should resolve repeated fields are combined | `markdown_negotiation::should_resolve_repeated_fields_are_combined` | Separate fields carry the Markdown and lower-quality JSON ranges. Markdown wins from either default. |
| MarkdownNegotiationTest.kt | should resolve identical ranges use first occurrence | `markdown_negotiation::should_resolve_identical_ranges_use_first_occurrence` | The first of two equally specific Markdown ranges has zero quality and preserves each default. |
| MarkdownNegotiationTest.kt | should resolve specific zero quality beats text wildcard | `markdown_negotiation::should_resolve_specific_zero_quality_beats_text_wildcard` | The explicit zero-quality Markdown range alongside the text wildcard preserves each default. |
| MarkdownNegotiationTest.kt | should resolve UTF-8 parameter specificity beats an unparameterized range | `markdown_negotiation::should_resolve_utf_8_parameter_specificity_beats_an_unparameterized_range` | The more specific UTF-8 Markdown range has lower quality than either default offer, so both defaults win. |
| MarkdownNegotiationTest.kt | should resolve markdown and wildcard tie favors default | `markdown_negotiation::should_resolve_markdown_and_wildcard_tie_favors_default` | The broad wildcard ties the Markdown offer at full quality and preserves each default. |
| MarkdownNegotiationTest.kt | should resolve quoted UTF-8 charset matches | `markdown_negotiation::should_resolve_quoted_utf_8_charset_matches` | The quoted UTF-8 charset matches Markdown, which wins from either default. |
| MarkdownNegotiationTest.kt | should resolve realistic browser accept stays HTML | `markdown_negotiation::should_resolve_realistic_browser_accept_stays_html` | The realistic browser Accept field preserves JSON and HTML as their respective defaults. |
| TypedPageCreateTest.kt | omitted and explicit null type retain exact legacy bytes including reserved filenames | `typed_page_create::omitted_and_explicit_null_type_retain_exact_legacy_bytes_including_reserved_filenames` | Omitted and null type each return 201, write the original bytes under the reserved filename, and return the hash of those bytes. |
| TypedPageCreateTest.kt | omitted and null type preserve legacy noncharacters and separators through real HTTP creation | `typed_page_create::omitted_and_null_type_preserve_legacy_noncharacters_and_separators_through_real_http_creation` | Both type forms preserve each of the four code points in the title, slug and body, with the original filename, exact bytes and response hash. |
| TypedPageCreateTest.kt | human typed creation rejects actual reserved title and slug filenames and accepts the custom-slug remedy | `typed_page_create::human_typed_creation_rejects_actual_reserved_title_and_slug_filenames_and_accepts_the_custom_slug_remedy` | An enforced editor gets the original 400 diagnostics with no files, dirty rows or proposals. The custom-slug remedy writes string title, slug and type. |
| TypedPageCreateTest.kt | typed punctuation Unicode and numeric-looking values are string scalars with verbatim bodies | `typed_page_create::typed_punctuation_unicode_and_numeric_looking_values_are_string_scalars_with_verbatim_bodies` | All six type values produce the original bytes and hash. The YAML oracle and product reader check the string scalar, and the body survives strict UTF-8 decoding verbatim. |
| TypedPageCreateTest.kt | invalid typed inputs return the frozen 400 code and name the actual validation field without writes | `typed_page_create::invalid_typed_inputs_return_the_frozen_400_code_and_name_the_actual_validation_field_without_writes` | Each original request returns 400 with the frozen code, the named field where applicable, and the Unicode diagnostics where asserted. File count and the dirty journal stay unchanged. |
| TypedPageCreateTest.kt | invalid typed agent inputs cannot mint a page id or file a degraded proposal | `typed_page_create::invalid_typed_agent_inputs_cannot_mint_a_page_id_or_file_a_degraded_proposal` | An out-of-glob COMMIT agent gets the original 400 code for all invalid and reserved inputs. The fixture observes no proposal, dirty row, file or consumed page ID. |
| TypedPageCreateTest.kt | escaped JSON surrogate pairs succeed and UTF-8 preserves astral metadata and body | `typed_page_create::escaped_json_surrogate_pairs_succeed_and_utf_8_preserves_astral_metadata_and_body` | The raw escaped JSON reaches the composed route and returns 201. Exact disk bytes preserve astral metadata, body and separators, and the oracle reads the type. |
| TypedPageCreateTest.kt | typed composition is capped after the added line and accepts the exact byte boundary | `typed_page_create::typed_composition_is_capped_after_the_added_line_and_accepts_the_exact_byte_boundary` | Both request bodies fit the ingress cap. The exact composed byte boundary creates the expected file. One extra byte gets 413 `body_too_large` and leaves the file count unchanged. |
| TypedPageCreateTest.kt | independent oracle discriminates the legacy nonprintable output from valid typed composition | `typed_page_create::independent_oracle_discriminates_the_legacy_nonprintable_output_from_valid_typed_composition` | The independent YAML oracle refuses both legacy noncharacter headers. Typed composition also refuses those inputs and accepts the astral title. |
| CreateApplyDifferentialTest.kt | a legacy direct POST-create and degrade->approve create produce byte-identical on-disk bytes | `create_apply_differential::a_legacy_direct_post_create_and_degrade_approve_create_produce_byte_identical_on_disk_bytes` | Identical requests with the type omitted exercise enforced editor direct create (201), COMMIT agent degradation (202) and admin approval (200) in isolated roots with matching deterministic IDs. The stored proposal bytes match the direct file before approval, the path is absent until approval, and both final files match byte for byte. |
| CreateApplyDifferentialTest.kt | a Reference direct POST-create and degrade->approve create produce byte-identical on-disk bytes | `create_apply_differential::a_reference_direct_post_create_and_degrade_approve_create_produce_byte_identical_on_disk_bytes` | The same enforced flows and byte assertions pass with the explicit type. The independent YAML reader finds `Reference` in the approved file's header. |
| FrontmatterExtractionTest.kt | composeDocument escapes newline/CR/tab in a scalar so the reader round-trips it EXACTLY | `index_frontmatter::compose_document_escapes_newline_cr_tab_in_a_scalar_so_the_reader_round_trips_it_exactly` | Ported in plainbase-testkit with the original inputs and exact title and slug assertions through the composer and page frontmatter reader. |
| WriteRouteCreateTest.kt | a POST creates a page at the §A4 path with composed frontmatter + body; 201 + content_hash + ETag | `write_route_create::a_post_creates_a_page_at_the_a4_path_with_composed_frontmatter_body_201_content_hash_etag` | Returns 201 with a quoted ETag matching the response hash and no warning. The original `guides/new-page.md` bytes hash to the same value. The lossily decoded text contains the seeded ID, quoted title and body. |
| WriteRouteCreateTest.kt | the created page reads back by its seeded id: path, materialized id, title, body | `write_route_create::the_created_page_reads_back_by_its_seeded_id_path_materialized_id_title_body` | POST returns 201. GET by the first injected ID returns 200, the expected path and title, `id_materialized` with primitive text `true`, the frontmatter ID and the expected Markdown body substring. |
| WriteRouteCreateTest.kt | an adversarial title composes to valid YAML and the served title equals what was sent | `write_route_create::an_adversarial_title_composes_to_valid_yaml_and_the_served_title_equals_what_was_sent` | All 11 original titles survive POST and GET by the seeded ID, including quotes, backslashes and Unicode. |
| WriteRouteCreateTest.kt | a supplied slug drives the filename and the canonical url/slug | `write_route_create::a_supplied_slug_drives_the_filename_and_the_canonical_url_slug` | Creates `guides/short.md`. Reading by the seeded ID returns slug `short` and a canonical URL ending in `short`. |
| WriteRouteCreateTest.kt | a create whose composed document exceeds the cap is 413 body_too_large; nothing written | `write_route_create::a_create_whose_composed_document_exceeds_the_cap_is_413_body_too_large_nothing_written` | The JSON request fits the ingress cap, and composition pushes the document over it. The route returns 413 `body_too_large` with the configured `max_bytes` and leaves the file count unchanged. |
| WriteGoldenTest.kt | write-post-ok.json: a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | `conformance::write_golden::write_post_ok_json_a_201_create_returns_id_url_content_hash_commit_null_warning_absent` | The composed POST returns 201 with the seeded ID, `/docs/guides/golden-create`, the hash of the exact composed bytes and present-null `commit`. The golden excludes `warning`, and the snapshot supplies the same URL. |
| WriteGoldenTest.kt | write-post-ok-unicode.json: a 201 create's url is the slugified urlPath, NOT the raw on-disk path | `conformance::write_golden::write_post_ok_unicode_json_a_201_creates_url_is_the_slugified_url_path_not_the_raw_on_disk_path` | The composed POST returns 201 and matches the golden for `Café Ω`, including the byte-derived hash. The published page and response both carry `/docs/guides/caf%C3%A9-%CF%89`. |
| WriteRouteCreateNativeTest.kt | post creates a page and the created page reads back, natively | `write_route_create_native::post_creates_a_page_and_the_created_page_reads_back_natively` | The compiled create route returns 201 with primitive hash content. Immediate canonical-path GET returns 200 with the original path and title. |
| WriteRouteCreateNativeTest.kt | typed POST decodes its optional field and preserves astral metadata natively | `write_route_create_native::typed_post_decodes_its_optional_field_and_preserves_astral_metadata_natively` | The compiled route returns 201 for the typed surrogate pair, reads the astral type by ID, and rejects a lone body surrogate with the original 400 code. |

## Request boundaries

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only lying Content-Length | `routes::route_boundary_support::tests::lying_content_length_does_not_bypass_the_cap` | A declared length smaller than the cap cannot permit an over-cap stream. |
| n/a | Rust-only absent Content-Length | `routes::route_boundary_support::tests::absent_content_length_still_enforces_the_cap` | With no declared length, two data frames each fit under the cap but exceed it together and the reader refuses the body. |
| n/a | Rust-only short Content-Length body | `routes::route_boundary_support::tests::short_content_length_body_is_refused` | A body ending before the declared length yields the typed short-body error and the frozen 400 envelope. |
| n/a | Rust-only HEAD representation metadata | `routes::route_support::tests::head_keeps_status_type_and_length_with_an_empty_body` | The wrapper retains 404, the text media type and the 18-byte representation length while emitting zero body bytes. |
| n/a | Rust-only correctly framed body | `routes::route_boundary_support::tests::correctly_framed_body_is_copied_byte_for_byte` | At the exact cap, the returned bytes preserve the full UTF-8 body including its final newline. Dropping that byte from the copy fails this case alone. |
| RouteBoundarySupport.kt | Root pin with a request-target fragment (`?root=docs#extra`) | recorded difference (R5-A8) | Kotlin returns 400 `invalid_root`. Rust pins the part before `#` (`docs`) because the URI parser drops the request target's fragment. Record this difference in the release notes. |
| RouteSupport.kt | Case matching for the `id` query parameter | `routes::route_support::tests::id_parameter_matches_ascii_case_only` | Kotlin's Ktor matched `ıd` to `id` only in small queries. Rust matches `id` with ASCII case-insensitivity only, so `ıd` and `İd` are separate parameter names. Record this difference in the release notes. |

## Frontend embedding

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| n/a | Rust-only generator with a directory | `frontend_embedding::frontend_table_generator_embeds_a_directory` | The shared generator emits 11 ordered entries and uses relative bundle keys with absolute byte sources, including nested assets and themes. |
| n/a | Rust-only generator without input | `frontend_embedding::frontend_table_generator_has_no_entries_without_input` | The shared generator emits a valid empty table when no distribution is configured. |
| n/a | Rust-only embedded shell fixture | `frontend_embedding::embedded_index_matches_fixture` | The compiled `index.html` matches the committed frontend fixture byte for byte. The test prints the embedded bytes' SHA-256 for probes. |
| n/a | Rust-only missing theme builtin | `frontend_embedding::missing_embedded_theme_builtin_reports_its_path` | An empty bundle refuses with the exact light stylesheet message. A light-only bundle refuses with the exact dark stylesheet message. |

## REST refusal support

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| RouteSupport.kt | Rust-only funnel order | `routes::route_support::tests::funnel_checks_denial_reason_before_principal_type` | Checks the status, code and exact message for all three topology denials with an anonymous principal, plus both anonymous and authenticated policy denials. |
| RouteSupport.kt | Rust-only BUILTIN cookie mutation without CSRF | `route_support::builtin_cookie_mutation_without_csrf_is_forbidden` | Resolves a persisted BUILTIN session cookie inside an admitted hop. The mutation boundary refuses it with 403 `csrf_failed` and the expected message before invoking save. |
| RouteSupport.kt | Rust-only BUILTIN anonymous mutation through CSRF | `route_support::builtin_anonymous_mutation_passes_csrf_to_facade_unauthorized` | An anonymous request passes the same mutation boundary, calls the enforced guarded save on an indexed page and receives 401 `unauthorized` with `Authentication required`. |
| RouteSupport.kt | Rust-only 409 retry URL query | `routes::route_support::tests::conflict_retry_urls_keep_the_raw_query` | Checks status 409 and the exact query-pinned candidate URLs, including the encoded path and original query. Dropping the original query failed this test alone before exact restoration. |

## Page identity and health reads

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| FrontmatterIdWireTest.kt | a materialized in-file id is present in frontmatter and equals the top-level id | `frontmatter_id_wire::a_materialized_in_file_id_is_present_in_frontmatter_and_equals_the_top_level_id` | The by-path read echoes the indexed in-file UUID in both places and sets `id_materialized` to true. |
| FrontmatterIdWireTest.kt | a REJECTED in-file id (duplicate claim) is omitted from frontmatter; the top-level id is the resolved one | `frontmatter_id_wire::a_rejected_in_file_id_duplicate_claim_is_omitted_from_frontmatter_the_top_level_id_is_the_resolved_one` | The later path reports `id_materialized: false` and a different top-level ID, omits `frontmatter.id`, and keeps the raw claim in Markdown. The first path still echoes the claimed ID twice. |
| HealthRouteTest.kt | healthz returns ok with version | `health_route::healthz_returns_ok_with_version` | The Rust integration gate runs the Kotlin native case through the composed module over the guarded service fixture. It checks 200, the JSON media type with parameters stripped, `status: ok`, and the current build version. |

## Markdown and search reads

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| MarkdownRouteTest.kt | REST Markdown is the indexed source while JSON stays byte-identical | `markdown_route::rest_markdown_is_the_indexed_source_while_json_stays_byte_identical` | The default, explicit and conditional JSON reads stay 200 and byte-identical. Markdown by ID and alias matches the source bytes and carries its own headers. |
| MarkdownRouteTest.kt | a Markdown REST failure remains structured and carries the local cache policy | `markdown_route::a_markdown_rest_failure_remains_structured_and_carries_the_local_cache_policy` | The missing page returns 404 `page_not_found`, no ETag, `Vary: Accept`, and `Cache-Control: no-store`. |
| n/a | Rust-only enforced anonymous page read 401 before validators | `markdown_route::enforced_anonymous_page_read_returns_401_before_validators` | An authenticated read supplies the live ETag. The same request without credentials returns 401 `unauthorized` without an ETag even with a matching validator. |
| SearchGoldenTest.kt | GET /api/v1/search matches the frozen sentinel single-hit golden (score-normalized) | `search_golden::get_api_v1_search_matches_the_frozen_sentinel_single_hit_golden_score_normalized` | The published corpus has exactly one section matching `blameless`. HTTP returns the frozen hit with a finite numeric score and present-null commit. |
| SearchGoldenTest.kt | GET /api/v1/search matches the frozen zero-hit golden (empty result is success, §A1) | `search_golden::get_api_v1_search_matches_the_frozen_zero_hit_golden_empty_result_is_success_a1` | The `xyzzyplugh` request returns 200 with the exact parsed zero-hit golden. |
| SearchGoldenTest.kt | invalid_query error envelopes match the frozen goldens (§A1/§A5; messages name the rule) | `search_golden::invalid_query_error_envelopes_match_the_frozen_goldens_a1_a5_messages_name_the_rule` | All seven original requests return 400 and match their committed JSON envelopes. |
| SearchGoldenTest.kt | the malformed-percent-encoding envelope matches the frozen golden (§A1 family; raw socket : never a 500) | deferred | `search_golden::the_malformed_percent_encoding_envelope_matches_the_frozen_golden_a1_family_raw_socket_never_a_500` sends the original raw request and checks the exact HTTP status line and parsed golden. The macOS executor sandbox refused the loopback bind. The r-read coordinator owns the unrestricted rerun. |

## Health response compatibility

| Kotlin file | Scenario | Rust disposition | Reason |
| --- | --- | --- | --- |
| HealthRoute.kt | `/healthz` with `Accept-Charset` | recorded difference | Ktor could encode the JSON body in a requested charset such as UTF-16. Rust always emits UTF-8 JSON. Record this difference in the release notes. |

## Auth request authority

| Kotlin file | Scenario | Rust disposition | Reason |
| --- | --- | --- | --- |
| CsrfGuard.kt | Logout or password change without a Host header | recorded difference | CIO may reverse-resolve the accepted connection's local address. Rust uses the local IP literal and port (with brackets for IPv6). The `http-server` job owns listener insertion of `LocalAuthority`, and the route harness supplies it directly. A request without usable authority fails the origin check after token validation. Record this difference in the release notes. |

Auth service, presented cookie decode, malformed explicit Host port, proxy token issuance and response
encoding failures retain their error through the admitted hop. The auth HTTP boundary logs the error
chain and returns the frozen 500 envelope, corresponding to the catch-all in `KtorServer.kt:605-615`.

## Body credential gate

The login, bootstrap and reset cases with nonblank credentials also exercise the auth services, so their
results are in the [service ledger](../domain/service.md).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| BodyCredentialGateTest.kt | a blank login username → 400 invalid_auth_request (service not called: no credential oracle) | `body_credential_gate::a_blank_login_username_400_invalid_auth_request_service_not_called_no_credential_oracle` | The original loopback login with an empty username and the seeded editor's password returns 400 `invalid_auth_request`. |
| BodyCredentialGateTest.kt | a blank login password → 400 invalid_auth_request | `body_credential_gate::a_blank_login_password_400_invalid_auth_request` | Loopback login for the seeded `alice` with an empty password returns 400 `invalid_auth_request`. |
| BodyCredentialGateTest.kt | a blank setup/consume token → 400 invalid_auth_request (not setup_token_invalid: the body is malformed) | `body_credential_gate::a_blank_setup_consume_token_400_invalid_auth_request_not_setup_token_invalid_the_body_is_malformed` | A blank token with the original `root` and `pw` fields returns 400 `invalid_auth_request`. |
| BodyCredentialGateTest.kt | a blank reset/consume new_password → 400 invalid_auth_request | `body_credential_gate::a_blank_reset_consume_new_password_400_invalid_auth_request` | A blank new password with token `pb_x` returns 400 `invalid_auth_request`. |

## Session route controls

| Kotlin file | Scenario | Rust test | Reason |
| --- | --- | --- | --- |
| SessionRoutes.kt | Rust-only builtin session mode | `session_flow::builtin_session_reports_builtin_auth_mode` | An anonymous builtin session probe returns 200 with `authenticated: false` and `auth_mode: "builtin"`. |
| AuthRoutes.kt | Rust-only enforced builtin logout without a CSRF token | `session_flow::enforced_builtin_logout_without_csrf_returns_403` | A logged-in cookie client gets 403 `csrf_failed` and stays authenticated. With the issued token and the same Origin, the request without Host reaches 204 using the local connection address. |

## Browser redirects

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| n/a | Rust-only enforced anonymous Markdown permalink | `rest_redirect::rust_only::enforced_anonymous_markdown_permalink_returns_401` | Requests a live page's bare permalink with `Accept: text/markdown` and no credentials. Enforced builtin auth gives 401 `unauthorized` with `Authentication required`. |

## Asset reads and theme panic containment

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| AssetRouteTest.kt | a content-tree asset serves with its mapped content type | `asset_route::a_content_tree_asset_serves_with_its_mapped_content_type` | The demo tree SVG returns 200 and `image/svg+xml` with media type parameters excluded. |
| AssetRouteTest.kt | a lowercase mmd asset returns exact source bytes as an octet stream | `asset_route::a_lowercase_mmd_asset_returns_exact_source_bytes_as_an_octet_stream` | The lowercase `.mmd` returns 200, octet-stream, `nosniff` and the complete BOM and CRLF bytes. Stripping the BOM failed this test alone before exact restoration. |
| AssetRouteTest.kt | a NON-bundle indexed content asset whose on-disk file vanished is 404 | `asset_route::a_non_bundle_indexed_content_asset_whose_on_disk_file_vanished_is_404` | `orphan.bin` returns 200 before deletion and 404 afterward while it remains in the published snapshot. |
| AssetRouteTest.kt | enforced anonymous: a shadow at a bundle path still serves the PUBLIC bundle bytes, never the planted content | `asset_route::enforced_anonymous_a_shadow_at_a_bundle_path_still_serves_the_public_bundle_bytes_never_the_planted_content` | Under enforced builtin auth, an anonymous caller gets 200 and the exact embedded JS and CSS despite the seeded shadows. |
| AssetRouteTest.kt | the per-asset sandbox CSP is keyed to the served content type | `asset_route::the_per_asset_sandbox_csp_is_keyed_to_the_served_content_type` | SVG and PDF get the sandbox policy. PNG and HTML get no CSP, and the HTML is served as octet-stream with `nosniff`. All four return 200. |
| n/a | Rust-only theme 500 headers on a hop panic | `asset_route::theme_500_headers_on_a_hop_panic` | The OFF-mode light theme read panics once inside the blocking hop. The handler returns the frozen 500 JSON with exactly one `no-store` and one `nosniff` header. |

## Page create route cases

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| WriteRouteCreateTest.kt | a POST onto an existing fixture path is 409 page_exists and does not clobber the file | `write_route_create::a_post_onto_an_existing_fixture_path_is_409_page_exists_and_does_not_clobber_the_file` | The existing deploy guide returns 409 `page_exists` with its original path, and its bytes are unchanged. |
| WriteRouteCreateTest.kt | a blank title, a traversal folder, or malformed JSON is 400 invalid_create_request | `write_route_create::a_blank_title_a_traversal_folder_or_malformed_json_is_400_invalid_create_request` | Each original invalid body returns 400 `invalid_create_request`, and the tree's regular-file count is unchanged. |
| WriteRouteCreateTest.kt | a POST into a not-yet-existing folder creates the dirs and round-trips | `write_route_create::a_post_into_a_not_yet_existing_folder_creates_the_dirs_and_round_trips` | POST returns 201 and creates `brand/new/x.md`. GET by the seeded ID returns 200 with that path. |
| WriteRouteCreateTest.kt | a 0-byte crash-residue .md is honored (409 page_exists, no clobber) and indexes as an empty page | `write_route_create::a_0_byte_crash_residue_md_is_honored_409_page_exists_no_clobber_and_indexes_as_an_empty_page` | The initial rebuild makes the zero-byte `residue.md` readable by path. The colliding POST returns 409 `page_exists` for that path and leaves zero bytes on disk. |
| none (Rust-only) | enforced anonymous create returns 401 | `write_route_create::enforced_anonymous_create_returns_401` | A valid JSON POST without credentials under enforced builtin authentication returns 401 `unauthorized` with `Authentication required`. The target file remains absent. |
| none (Rust-only) | malformed Content-Type is rejected before the body is read | `write_route_create::malformed_content_type_is_rejected_before_reading_the_body` | Comma-separated and trailing-comma fields return 415 `unsupported_media_type` before the `100-continue` body is polled. JSON with trailing or interleaved empty parameter slots, a charset, or a quoted comma returns 201. |
| none (Rust-only) | typed reserved filename takes precedence over an unpaired surrogate in the folder | `write_route_create::typed_reserved_filename_takes_precedence_over_an_unpaired_surrogate_in_the_folder` | With a registered root, `"\uD800"`, `index` and `Reference` return the reserved `index.md` 400 message with no writes. |
| none (Rust-only) | an enforced anonymous create refuses a lone surrogate in the folder | `write_route_create::enforced_anonymous_create_refuses_a_lone_surrogate_in_the_folder`, `write_route_create::auth_off_create_rejects_an_unpaired_surrogate_folder_without_writing` | A lone UTF-16 surrogate in `folder` is refused with 400 before authorization; Kotlin's JVM string reached the policy check and answered 401. The Rust tests assert `invalid_create_request` and no file writes. |
| none (Rust-only) | the OKF oracle distinguishes raw and escaped NEL | `write_route_create::oracle_controls::okf_oracle_preserves_scalar_values_without_flattening_the_mapping` | Raw U+0085 in the quoted fixture folds to a space. The `\N` escape yields U+0085 in the decoded scalar. |

## Composed HTTP module

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| HealthRouteTest.kt | root redirects to the primary root | `health_route::root_redirects_to_the_primary_root` | GET `/` through the composed module returns 302 with `Location: /docs`. The test client observes the redirect directly. |
| none (Rust-only) | registrations are reached in OFF mode | `health_route::registrations_are_reached_in_off_mode` | Open tree reads and browser registrations are reachable. Password, session and token administration routes are absent. PUT to the bare by-path route with a query ID reaches save validation and returns 415 `unsupported_media_type`. |
| none (Rust-only) | registrations are reached in enforced BUILTIN mode | `health_route::registrations_are_reached_in_enforced_builtin_mode` | Login and setup reach public request validation. Session is public, while anonymous tree, user administration and token management are refused. Removing the admin matcher makes the encoded admin probe fail. |
| none (Rust-only) | registrations are reached in enforced PROXY mode | `health_route::registrations_are_reached_in_enforced_proxy_mode` | Password and user administration routes are absent. Session is public, while anonymous tree and token management are refused. |
| none (Rust-only) | managed module has no MCP route | `health_route::managed_module_has_no_mcp_route` | Health returns the configured instance header for the published Host. The same Host gets the REST fallback for the MCP path. In all three unmanaged cases, the MCP registration instead reaches its credential gate. |
| none (Rust-only) | primary root redirect preserves the query | `health_route::primary_root_redirect_preserves_the_query` | GET `/?mode=edit` returns 302 with `Location: /docs?mode=edit`. Passing an empty query to the redirect helper failed this test alone before the original bytes were restored. |
| none (Rust-only) | mounted top-level inventory reaches handlers in every auth mode | `health_route::mounted_top_level_inventory_reaches_handlers_in_every_auth_mode` | For OFF, BUILTIN and PROXY, sends a request under each inventoried segment and checks the handler's status. An absent root outside the inventory gets the negotiated 404 from the content fallback. |

The three registration tests derive expected methods from the composed router. They check explicit
HEAD refusals and wrong-method fallbacks, exercise supported methods with encoded literals and doubled
interior slashes, and verify that variants of all three API fallback patterns echo the original path
in a 404 envelope without `Allow`.

## Admin reindex

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| AdminRouteTest.kt | reindex succeeds: 200 {status:ok, pages:N}, and a known term is still searchable afterward | `admin_route::reindex_succeeds_200_status_ok_pages_n_and_a_known_term_is_still_searchable_afterward` | Reindex returns 200 with `status` equal to `ok` and the current page count. `blameless` still has hits in the demo search index. |
| AdminRouteTest.kt | reindex reports accepted pages and removes a proven victim without changing the holder | `admin_route::reindex_reports_accepted_pages_and_removes_a_proven_victim_without_changing_the_holder` | The operator proof leaves the victim searchable until reindex, then only the anchor remains. The accepted page count is one, the original two-page holder has the same identity, and the checkpoint and victim bytes are unchanged. |
| AdminRouteTest.kt | the single-flight returns InFlight to a concurrent reindex; the flag releases for the next call | `admin_route::the_single_flight_returns_in_flight_to_a_concurrent_reindex_the_flag_releases_for_the_next_call` | The overlapping reindex POST returns 409 and leaves the completion count at zero. Releasing the first swap and sending another POST produces two 200 responses and one callback per successful reindex. |
| AdminRouteTest.kt | a thrown rebuild yields a 500 envelope but releases the flag; a follow-up POST succeeds | `admin_route::a_thrown_rebuild_yields_a_500_envelope_but_releases_the_flag_a_follow_up_post_succeeds` | The scripted engine error returns 500 `internal_error` and leaves the completion count at zero. The recovered reindex and subsequent rescan each return 200 and invoke the callback once. |

## Bearer CSRF and admin credentials

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| BearerExemptCsrfTest.kt | an agent bearer PUT is ACCEPTED with NO X-CSRF-Token (bearer is CSRF-exempt) | `bearer_exempt_csrf::an_agent_bearer_put_is_accepted_with_no_x_csrf_token_bearer_is_csrf_exempt` | In enforced builtin mode a commit bearer sends the original markdown PUT with the current If-Match and no CSRF token, and receives 202 Accepted. |
| BearerExemptCsrfTest.kt | the SAME PUT via a cookie session WITHOUT a CSRF token → 403 csrf_failed | `bearer_exempt_csrf::the_same_put_via_a_cookie_session_without_a_csrf_token_403_csrf_failed` | The same markdown PUT and current If-Match use the seeded editor's session cookie without its CSRF token and receive 403 `csrf_failed`. |
| BodyCredentialGateTest.kt | a blank admin-create username → 400 invalid_auth_request | `body_credential_gate::a_blank_admin_create_username_400_invalid_auth_request` | The seeded builtin admin sends an empty username and role `editor` with the login cookie and its CSRF token. The route returns 400 `invalid_auth_request`. |

## Cookie transport refusal and session CSRF

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| CookieRefusal421Test.kt | an insecure-transport credential → 421 transport_insecure with a credential-generic message (not 'bearer') | `cookie_refusal_421::an_insecure_transport_credential_421_transport_insecure_with_a_credential_generic_message_not_bearer` | Injected extraction refusal on the original login returns 421 `transport_insecure`. The decoded message uses credential-generic wording. |
| CookieRefusal421Test.kt | over a secure transport the same login reaches the handler (no 421) | `cookie_refusal_421::over_a_secure_transport_the_same_login_reaches_the_handler_no_421` | The original seeded editor and login request use the loopback context and avoid the insecure-transport status. |
| CsrfTest.kt | a cookie-auth logout WITHOUT a CSRF token → 403 csrf_failed | `csrf::a_cookie_auth_logout_without_a_csrf_token_403_csrf_failed` | Logout carries the login cookie and omits the synchronizer token. The response is 403 `csrf_failed`. |
| CsrfTest.kt | a cookie-auth logout WITH the correct CSRF token passes | `csrf::a_cookie_auth_logout_with_the_correct_csrf_token_passes` | Logout carries the login cookie and its token, omits Origin and receives 204. |
| CsrfTest.kt | a WRONG CSRF token → 403 csrf_failed | `csrf::a_wrong_csrf_token_403_csrf_failed` | Logout carries the login cookie and the original wrong token. The assertion checks 403. |
| CsrfTest.kt | a cross-session CSRF token (minted for session A, presented on session B) → rejected | `csrf::a_cross_session_csrf_token_minted_for_session_a_presented_on_session_b_rejected` | Bob's cookie jar sends Alice's token and receives 403. |
| CsrfTest.kt | a present cross-origin Origin is rejected; the correct token + a same-origin/absent Origin passes | `csrf::a_present_cross_origin_origin_is_rejected_the_correct_token_a_same_origin_absent_origin_passes` | The declaration sends the correct token with `https://evil.example.com` and asserts 403. |

## Retained companion auth assertions

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/local/CompanionProtectedRoutingTest.kt | builtin cookies session csrf generation origins and bearer precedence use the existing security graph | `companion_protected_routing::builtin_cookies_session_csrf_generation_origins_and_bearer_precedence_use_the_existing_security_graph` (pending host rerun) | The loopback test covers the login cookie attributes, session identity and count, missing/wrong/cross-session CSRF, foreign-Origin bearer precedence, all three accepted logout header forms, and admin versus reader route statuses. The desktop ruling retires the companion Secure attribute, its origin variants and generation transitions. The sandbox denied the bind. The round coordinator owns the host rerun. |
| frameworks/local/CompanionProtectedRoutingTest.kt | off content ignores stale builtin cookie and proxy identity while TCP spoof cannot issue trusted context | `companion_protected_routing::off_content_ignores_stale_builtin_cookie_and_proxy_identity_while_tcp_spoof_cannot_issue_trusted_context` | The loopback test observes, through a test-only observer on the installed extractor, the production extractor answer Anonymous for the stale cookie and forged forwarding claims, and Agent for the read bearer. It also checks OFF login 404 and the separate builtin admin refusal 401. The privileged companion context is retired under the desktop ruling. Passes on the host. |
| frameworks/local/CompanionProtectedRoutingTest.kt | actual protocol refusal and ordinary route error logs never disclose the capability | `companion_protected_routing::actual_protocol_refusal_and_ordinary_route_error_logs_never_disclose_the_capability` | The ordinary admin token GET supplies an invalid test bearer, receives 401 and checks that the body, all header values, and every captured tracing message and error chain omit it. The desktop ruling retires the capability header and private challenge 400. |

## Public auth routes under enforcement

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/PublicAllowlistLetsLoginThroughTest.kt | anonymous GET /api/v1/session reaches the handler (authenticated=false), never a 401 from check* | `public_allowlist_lets_login_through::anonymous_get_api_v1_session_reaches_the_handler_authenticated_false_never_a_401_from_check` | The public session route returns 200 and primitive content `false` for an anonymous request in enforced builtin mode. |
| frameworks/ktor/PublicAllowlistLetsLoginThroughTest.kt | a GATED route (PUT a page) anonymous → 401 unauthorized | `public_allowlist_lets_login_through::a_gated_route_put_a_page_anonymous_401_unauthorized` | The anonymous markdown PUT uses the seeded page ID and quoted current If-Match and returns 401 `unauthorized` under enforced builtin policy. |
| frameworks/ktor/PublicAllowlistLetsLoginThroughTest.kt | under proxy mode: login/setup/admin-users STAY 404, but /session is PUBLIC (200, authenticated=false) | `public_allowlist_lets_login_through::under_proxy_mode_login_setup_admin_users_stay_404_but_session_is_public_200_authenticated_false` | Under enforced proxy mode with secret `s`, anonymous login, setup consume and admin users each return 404. Session returns 200 with primitive content `authenticated=false` and `auth_mode=proxy`. |

## Bootstrap token consume

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/SetupTokenTest.kt | a token presented via the URL/query is NOT accepted (only the body) | `setup_token::a_token_presented_via_the_url_query_is_not_accepted_only_the_body` | In enforced mode the minted token appears only in the query. The body has `root` and `pw` but no token, and the route returns 400. |

## Enforced admin reindex

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| Rust only | enforced anonymous reindex returns 401 | `admin_route::rust_only::enforced_anonymous_reindex_returns_401` | The composed builtin module returns 401 for anonymous reindex and rescan POSTs under enforced policy. The test fails if either request reaches the completion callback. |

## Additional page create route cases

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| WriteRouteCreateTest.kt | a create refuses a symlinked-out-of-root folder and an ignored folder (P1 containment) | `write_route_create::a_create_refuses_a_symlinked_out_of_root_folder_and_an_ignored_folder_p1_containment` | A symlink to an outside directory and the `.secret` path each return 400 `invalid_create_request`. The outside directory stays empty and the ignored-folder request leaves the original file count unchanged. |
| WriteRouteCreateTest.kt | a title or slug containing a newline (delimiter injection) is 400 invalid_create_request | `write_route_create::a_title_or_slug_containing_a_newline_delimiter_injection_is_400_invalid_create_request` | A title containing a frontmatter delimiter on its own line and a slug containing a newline each return 400 `invalid_create_request`, with no change in the file count. Both original bodies omit the required `root`, so the assertion covers the generic request refusal. |
| WriteRouteCreateTest.kt | an over-cap create body is 413 body_too_large (lying Content-Length and streamed); nothing written | `write_route_create::an_over_cap_create_body_is_413_body_too_large_lying_content_length_and_streamed_nothing_written` | The same over-cap stream returns 413 with and without `Content-Length`. The response to the advertised length of 100 includes `body_too_large` and the configured `max_bytes`. The file count stays unchanged. |
| WriteRouteCreateTest.kt | a control or bidi char in folder is 400 invalid_create_request, not 500, with no dangling dirty row | `write_route_create::a_control_or_bidi_char_in_folder_is_400_invalid_create_request_not_500_with_no_dangling_dirty_row` | Folder names containing NUL, tab, and U+202E each return 400 `invalid_create_request`. The file count stays unchanged and the dirty journal stays empty. The original bodies omit the required `root`, so the assertion covers the generic request refusal. |
| WriteRouteCreateTest.kt | a folder that names an existing file is 400 invalid_create_request, not 503 | `write_route_create::a_folder_that_names_an_existing_file_is_400_invalid_create_request_not_503` | Creating under `guides/deploy-guide.md` returns 400 `invalid_create_request` and leaves the file's exact bytes intact. |
| WriteRouteCreateTest.kt | an NFC-equivalent on-disk sibling (not in the snapshot) makes the create 409 page_exists | `write_route_create::an_nfc_equivalent_on_disk_sibling_not_in_the_snapshot_makes_the_create_409_page_exists` | An NFD sibling added after the initial rebuild makes an NFC-equivalent create return 409 `page_exists`. Exactly one root entry normalizes to `café.md`. |
| WriteRouteCreateTest.kt | a JSON body with malformed UTF-8 in a string value is 400 invalid_create_request, not a corrupted page | `write_route_create::a_json_body_with_malformed_utf_8_in_a_string_value_is_400_invalid_create_request_not_a_corrupted_page` | A raw `0xFF` inside the JSON title returns 400 `invalid_create_request`, with the same file count and an empty dirty journal. The original body also omits the required `root`, which would trigger the same refusal after lossy decoding. |
| WriteRouteCreateTest.kt | a create into an NFC-equivalent existing parent dir reuses it (no duplicate parent, survives rebuild) | `write_route_create::a_create_into_an_nfc_equivalent_existing_parent_dir_reuses_it_no_duplicate_parent_survives_rebuild` | A create into `café` with an equivalent NFD directory added after rebuild returns 201. Exactly one directory normalizes to `café`. After rebuild the seeded ID returns 200 with path `café/in-cafe.md`. |
| WriteRouteCreateTest.kt | a POST without application/json is 415 unsupported_media_type; application/json (+charset) works | `write_route_create::a_post_without_application_json_is_415_unsupported_media_type_application_json_charset_works` | A JSON-looking body sent as `text/plain` and with no media type returns 415 `unsupported_media_type` without changing the file count. JSON with a UTF-8 charset returns 201. |
| WriteRouteCreateTest.kt | a create into a parent with NFC-colliding sibling dirs lands under the scan winner and survives rebuild | `write_route_create::a_create_into_a_parent_with_nfc_colliding_sibling_dirs_lands_under_the_scan_winner_and_survives_rebuild` | On a byte-preserving filesystem, asserts 201, writes only under the raw-byte winner, and reads `café/collided-parent.md` by the seeded ID after rebuild. The macOS fixture filesystem folded the two spellings and took Kotlin's early return. The coordinator's Linux gate owns execution of the two-directory branch. |
| WriteRouteCreateTest.kt | a create whose folder segment is _folder.yaml is 400 invalid_create_request; nothing created | `write_route_create::a_create_whose_folder_segment_is_folder_yaml_is_400_invalid_create_request_nothing_created` | Both `_folder.yaml` and `a/_folder.yaml` return 400 `invalid_create_request`. The top-level sidecar and `a` are absent, and the regular-file count is unchanged. |
| none (Rust-only) | untyped create writes a lone title surrogate as a question mark | `write_route_create::rust_only::untyped_create_writes_a_lone_title_surrogate_as_a_question_mark` | A raw JSON `\uD800` in the untyped title produces exact legacy file bytes with ASCII `?`. Substituting U+FFFD in the composer made the disk-byte assertion fail. |

## History and diff reads

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/HistoryRoutesTest.kt | GET /history returns commits newest-first with git_enabled true in git mode | `history_routes::get_history_returns_commits_newest_first_with_git_enabled_true_in_git_mode` | Commits `v1` and `v2` to the indexed page and checks `git_enabled`, two commits and the oracle's `HEAD` SHA first. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /history bounds the read with a default max-count (never an unbounded list) | `history_routes::get_history_bounds_the_read_with_a_default_max_count_never_an_unbounded_list` | The real history returns both commits. A delegating provider records a positive default limit passed to Git. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /history is empty-200 with git_enabled false when git is off | `history_routes::get_history_is_empty_200_with_git_enabled_false_when_git_is_off` | The seeded page with no-op history returns 200, a false capability flag and an empty commit array. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /history with git on but no commits is empty-200 with git_enabled true (the disambiguation) | `history_routes::get_history_with_git_on_but_no_commits_is_empty_200_with_git_enabled_true_the_disambiguation` | `git init` succeeds. The response for the uncommitted seeded page has `git_enabled` primitive content `true` and an empty commit array. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /history 404s for an unknown page id (page existence, distinct from the git flag) | `history_routes::get_history_404s_for_an_unknown_page_id_page_existence_distinct_from_the_git_flag` | The all-zero UUID is absent in demo-docs and its history read returns 404. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /history 400s for a non-canonical page id | `history_routes::get_history_400s_for_a_non_canonical_page_id` | A demo-docs history request for `not-a-uuid` returns 400. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /diff returns a unified diff with git_enabled true between two shas | `history_routes::get_diff_returns_a_unified_diff_with_git_enabled_true_between_two_shas` | Compares the oracle's `HEAD~1` and `HEAD`. Checks 200, a true capability flag and the `-first line` and `+second line` fragments. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /diff is empty-200 with git_enabled false when git is off | `history_routes::get_diff_is_empty_200_with_git_enabled_false_when_git_is_off` | The two 40-digit hex inputs return 200, a false capability flag and an empty diff string. |
| frameworks/ktor/HistoryRoutesTest.kt | GET /diff 400s for a malformed (non-hex) sha | `history_routes::get_diff_400s_for_a_malformed_non_hex_sha` | The request with `from=zzz&to=HEAD` returns 400 with Git disabled. |

The unknown-revision 404 and operational-failure 500 cases are tracked in [the service ledger](../domain/service.md).

## Markdown document reads

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| nativeTest/frameworks/ktor/MarkdownNativeTest.kt | Markdown preserves UTF-8 source bytes and headers in the native route | `markdown_native::markdown_preserves_utf_8_source_bytes_and_headers_in_the_native_route` | The BOM and CRLF file with Japanese text and an emoji, and the separate LF file with a final newline, both return exact bytes, 200, a parsed `text/markdown` media type with a UTF-8 charset, `no-store`, `nosniff` and no ETag. |
| nativeTest/frameworks/ktor/MarkdownNativeTest.kt | Markdown uses the same replacement decode as JSON for invalid UTF-8 | `markdown_native::markdown_uses_the_same_replacement_decode_as_json_for_invalid_utf_8` | The page with raw `FF FE` returns 200 for Markdown, whose bytes equal the UTF-8 encoding of the JSON `markdown` field. |
| frameworks/ktor/MarkdownRouteTest.kt | a permalink loser second-read miss and outage remain structured | `markdown_route::a_permalink_loser_second_read_miss_and_outage_remain_structured` | The second-read miss and the vanished `docs` root return 404 and 503 respectively, both with `no-store` and `Vary: Accept`. |

## Page read route precedence

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/ReadAuthzRouteTest.kt | routing precedence: GET /{id}/metadata + /{id}/validate-links are NOT shadowed by GET /{id} | `read_authz_route::routing_precedence_get_id_metadata_id_validate_links_are_not_shadowed_by_get_id` | For the same indexed ID and enforced read-only agent, metadata returns a `headings` array, link validation returns a `broken` array, and neither payload includes `markdown`. |

## Asset route conformance

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| AssetRouteTest.kt | traversal and malformed encoding are rejected; .md files are not assets | `asset_route::traversal_and_malformed_encoding_are_rejected_md_files_are_not_assets` | Rootless literal and encoded traversal return 400 `invalid_path`. The double-encoded path, Markdown page, and absent PNG return 404, with `not_found` checked for Markdown. |
| AssetRouteTest.kt | the SPA's own bundle files fall back to the embedded static assets | `asset_route::the_spas_own_bundle_files_fall_back_to_the_embedded_static_assets` | The script reference exists in the served shell and returns 200. |
| AssetRouteTest.kt | a content asset at a bundle path is shadowed BY the bundle (bundle-wins integrity), across the js AND css slots | `asset_route::a_content_asset_at_a_bundle_path_is_shadowed_by_the_bundle_bundle_wins_integrity_across_the_js_and_css_slots` | Both shell references return 200 with their original text after rebuilding with the shadows. The script text differs from the planted value and still returns 200 with the original text after the planted file is deleted without a rebuild. |
| AssetRouteTest.kt | enforced builtin: anonymous GET /assets/<bundle.js> → 200 (the shell + login page load) | `asset_route::enforced_builtin_anonymous_get_assets_bundle_js_200_the_shell_login_page_load` | Under enforced builtin auth, the anonymous caller follows the script reference from the served shell and gets 200. |
| AssetRouteTest.kt | enforced proxy: anonymous GET /assets/<bundle.js> → 200 | `asset_route::enforced_proxy_anonymous_get_assets_bundle_js_200` | Under enforced proxy auth with secret `s`, the anonymous caller follows the script reference from the served shell and gets 200. |
| AssetRouteTest.kt | enforced: anonymous GET /assets/<non-colliding content asset> → 401 (NOT 404 - no existence leak) | `asset_route::enforced_anonymous_get_assets_non_colliding_content_asset_401_not_404_no_existence_leak` | The shell script differs from the seeded `orphan-asset.bin` path and the rooted request for that asset returns 401. |
| AssetRouteTest.kt | enforced: anonymous GET /assets/<absent non-bundle> → 401 (same as a content asset - the oracle is closed) | `asset_route::enforced_anonymous_get_assets_absent_non_bundle_401_same_as_a_content_asset_the_oracle_is_closed` | The rooted request for the absent PNG returns the same 401 as a present non-bundle asset. |

## Shipped frontend bundle

These tests use the selected distribution and check that its `index.html` matches the embedded shell before reading its inventory. The mechanics ruling retires resource discovery through Java classloaders. The round-end coordinator owns execution against the real frontend distribution.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| FrontendBundleTest.kt | every top-level bundle entry that could name a root is a reserved segment | deferred | `frontend_bundle::every_top_level_bundle_entry_that_could_name_a_root_is_a_reserved_segment` checks the full reservation predicate for every `RootName` survivor. Requires the real frontend dist at the round-end step. |
| FrontendBundleTest.kt | the bundle's assets/ is FLAT: every entry is a dotted regular file, so none can name a root | deferred | `frontend_bundle::the_bundles_assets_is_flat_every_entry_is_a_dotted_regular_file_so_none_can_name_a_root` checks every asset entry for a dot and regular-file status. Requires the real frontend dist at the round-end step. |
| FrontendBundleTest.kt | the app stylesheets carry no palette declarations | deferred | `frontend_bundle::the_app_stylesheets_carry_no_palette_declarations` requires CSS assets and allows exactly one active-search faint override. Requires the real frontend dist at the round-end step. |
| FrontendBundleTest.kt | H2: the FrontendBundle ledger and the served tree name exactly the same top-level entries | deferred | `frontend_bundle::h2_the_frontend_bundle_ledger_and_the_served_tree_name_exactly_the_same_top_level_entries` compares files, directories and delegated entries with the distribution's actual top level. Requires the real frontend dist at the round-end step. |
| FrontendBundleTest.kt | _plainbase holds exactly the two non-empty regular fallback resources | deferred | `frontend_bundle::_plainbase_holds_exactly_the_two_non_empty_regular_fallback_resources` checks the exact two filenames, regular-file status and nonzero size. Requires the real frontend dist at the round-end step. |
| FrontendBundleTest.kt | every FrontendBundle.directories entry is FLAT: its route matches exactly ONE path segment | deferred | `frontend_bundle::every_frontend_bundle_directories_entry_is_flat_its_route_matches_exactly_one_path_segment` checks each declared directory for non-regular entries that the one-segment route cannot reach. Requires the real frontend dist at the round-end step. |

## Browser routing and transport refusal

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| RestRedirectTest.kt:113 | an insecure-transport credential is REFUSED (421) on /docs, /browse, /p, never downgraded to the shell/redirect | `rest_redirect::an_insecure_transport_credential_is_refused_421_on_docs_browse_p_never_downgraded_to_the_shell_redirect` | The enforced module rejects the original shell, home, browse and permalink requests with 421 and omits cache control on the same four responses. The three public bundle files each return 200. |
| RestRedirectTest.kt:169 | $path stays public under a refused transport credential | `rest_redirect::path_stays_public_under_a_refused_transport_credential` | Light, dark and custom theme URLs each return 200 with the insecure-transport extraction and their own empty content fixture. |
| RestRoutingTest.kt:124 | GET /docs/guides/deploy-guide serves the SPA shell with 200 (the SPA fetches via by-path) | `rest_routing::get_docs_guides_deploy_guide_serves_the_spa_shell_with_200_the_spa_fetches_via_by_path` | The canonical URL returns 200 with the root div, and the original missing page under `docs` also gets 200. |
| RestRoutingTest.kt:153 | a folder's URL prefix stays out of by-path space (ADR-0003: landing views are client-rendered) | `rest_routing::a_folders_url_prefix_stays_out_of_by_path_space_adr_0003_landing_views_are_client_rendered` | The `docs/guides` folder prefix misses the by-path API with 404 and its browser URL returns the shell status 200. |

## Native browser path decoding

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| nativeTest/frameworks/ktor/RootPathDecodingNativeTest.kt:37 | encodedRootSpellingIsAnInvariantAndServesTheSameShellPage | `root_path_decoding_native::encoded_root_spelling_is_an_invariant_and_serves_the_same_shell_page` | `/%64ocs/guides/deploy-guide` and `/docs/guides/deploy-guide` each return 200 on the first response and have identical body bytes. |
| nativeTest/frameworks/ktor/RootPathDecodingNativeTest.kt:50 | encodedSlashInARootTailIsRejected | `root_path_decoding_native::encoded_slash_in_a_root_tail_is_rejected` | `/docs%2Feng` returns a 404 shell with parsed UTF-8 HTML media type and the root div in its decoded text. |
| nativeTest/frameworks/ktor/RootPathDecodingNativeTest.kt:58 | encodedSlashInARootedPathIsRejected | `root_path_decoding_native::encoded_slash_in_a_rooted_path_is_rejected` | `/docs/a%2Fb` returns a 404 shell with parsed UTF-8 HTML media type and the root div in its decoded text. |
| nativeTest/frameworks/ktor/RootPathDecodingNativeTest.kt:66 | invalidUtf8InARootedPathServesTheShell | `root_path_decoding_native::invalid_utf8_in_a_rooted_path_serves_the_shell` | `/docs/%C3%28` returns a 404 shell with parsed UTF-8 HTML media type and the root div in its decoded text. |
| nativeTest/frameworks/ktor/RootPathDecodingNativeTest.kt:74 | validMultiByteUtf8InARootedPathServesTheShell | `root_path_decoding_native::valid_multi_byte_utf8_in_a_rooted_path_serves_the_shell` | `/docs/%E6%97%A5` returns a 200 shell with parsed UTF-8 HTML media type and the root div in its decoded text. |

## Root URL grammar

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| RootUrlGrammarTest.kt:34 | a rootless /nope tail is 404 with the shell body: no root named, so no root decision | `root_url_grammar::a_rootless_nope_tail_is_404_with_the_shell_body_no_root_named_so_no_root_decision` | The rootless URL returns the decoded shell at 404 without a Location. Adding the edit query still gives 404. |
| RootUrlGrammarTest.kt:50 | the rootless answer does not depend on the raw tail's percent-encoding | `root_url_grammar::the_rootless_answer_does_not_depend_on_the_raw_tails_percent_encoding` | The encoded Japanese tail returns the same decoded shell at 404. |
| RootUrlGrammarTest.kt:59 | known-root scoping: /docs/{path} and the bare /docs serve the shell, never a redirect | `root_url_grammar::known_root_scoping_docs_path_and_the_bare_docs_serve_the_shell_never_a_redirect` | The document, root, missing page, former grammar and trailing-slash URLs all get 200. The former grammar carries no Location. |
| RootUrlGrammarTest.kt:79 | an encoded slash is rejected inside a known root (%2F rejected) | `root_url_grammar::an_encoded_slash_is_rejected_inside_a_known_root_2f_rejected` | `/docs/a%2Fb` is 404 with the same decoded shell as the root. |
| RootUrlGrammarTest.kt:88 | assets mirror the grammar: a rootless tail 404s, bare known root 404s, the rooted form serves | `root_url_grammar::assets_mirror_the_grammar_a_rootless_tail_404s_bare_known_root_404s_the_rooted_form_serves` | The rootless asset is 404 without Location and still 404 with its query. The rooted asset is 200 and the bare root is 404. |
| RootUrlGrammarTest.kt:103 | bundle-wins precedes the root parse: the shell's own hashed bundle serves with zero hops | `root_url_grammar::bundle_wins_precedes_the_root_parse_the_shells_own_hashed_bundle_serves_with_zero_hops` | Finds the JavaScript URL in the decoded embedded shell and observes its first response at 200. |
| RootUrlGrammarTest.kt:115 | by-path requires the root segment; a bare known root is a 404 miss, not a 400 | `root_url_grammar::by_path_requires_the_root_segment_a_bare_known_root_is_a_404_miss_not_a_400` | The rooted guide is 200, its rootless spelling is 404, and a bare root is 404 containing `page_not_found`. |
| RootUrlGrammarTest.kt:127 | an EXTRA registry root is never treated as a legacy segment: its URL space misses cleanly (D12/D-C3-4) | `root_url_grammar::an_extra_registry_root_is_never_treated_as_a_legacy_segment_its_url_space_misses_cleanly_d12_d_c3_4` | A registered root without a scan source serves its shell and misses on by-path and assets. The shadowed page still resolves only under the primary. |
| RootUrlGrammarTest.kt:164 | /browse splits the root segment: rooted resolves, a bare root is invalid_path, an extra-root file 404s | `root_url_grammar::browse_splits_the_root_segment_rooted_resolves_a_bare_root_is_invalid_path_an_extra_root_file_404s` | The original assertions check the exact redirect Location and the bare-root 400. |
| RootUrlGrammarTest.kt:173 | the root landing redirects to the primary root, carrying any query through | `root_url_grammar::the_root_landing_redirects_to_the_primary_root_carrying_any_query_through` | Both home requests return 302 to `/docs`, preserving `?mode=edit` when present. |

## Shell and bundle caching

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ShellCachePolicyTest.kt:57 | the bare root remains a no-cache shell when Markdown is requested | `shell_cache_policy::the_bare_root_remains_a_no_cache_shell_when_markdown_is_requested` | `GET /docs` with `Accept: text/markdown` returns 200 and passes the shared shell cache and security header assertions. |
| ShellCachePolicyTest.kt:65 | an anonymous document request in enforced builtin mode serves a no-cache shell | `shell_cache_policy::an_anonymous_document_request_in_enforced_builtin_mode_serves_a_no_cache_shell` | Builtin enforcement gives 401 for anonymous `/api/v1/pages/by-path/docs/guides/deploy-guide`. The anonymous browser URL `/docs/guides/deploy-guide` gives 200 and passes the shared shell cache and security header assertions. |
| ShellCachePolicyTest.kt:85 | $path redirects without Cache-Control | `shell_cache_policy::path_redirects_without_cache_control` | The first responses are 302 from `/` to `/docs`, 301 from `/docs/old/deployment` to `/docs/guides/deploy-guide`, and 302 from `/browse/docs/guides/deploy-guide.md` to `/docs/guides/deploy-guide`. All three omit `Cache-Control`. |
| ShellCachePolicyTest.kt:96 | $path is served without Cache-Control | `shell_cache_policy::path_is_served_without_cache_control` | `/favicon.svg` and `/fonts/ibm-plex-sans-400.woff2` each return 200 without `Cache-Control`. |
| ShellCachePolicyTest.kt:105 | the shell's hashed script is served without Cache-Control | `shell_cache_policy::the_shells_hashed_script_is_served_without_cache_control` | Finds the `/assets/*.js` source in the decoded `/docs` shell and requests it. The script returns 200 without `Cache-Control`. |

## Static surface

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| StaticSurfaceTest.kt:36 | every top-level bundle entry is served or ledgered to its owning route | `static_surface::every_top_level_bundle_entry_is_served_or_ledgered_to_its_owning_route` | Each directly served entry in the selected fixture returns 200, its parsed media type with parameters and its exact file bytes. The shared bundle helper checks the selected `index.html` against the embedded table. The separate inventory and reservation tests retain delegated coverage. |
| StaticSurfaceTest.kt:61 | bundle directory files and the shell's hashed script are directly reachable | `static_surface::bundle_directory_files_and_the_shells_hashed_script_are_directly_reachable` | The original font and the first script reference in the decoded `/docs` shell each return 200, the parsed asset media type and the exact selected file bytes. |
| StaticSurfaceTest.kt:85 | index.html is the shell with HTML content type and shell security headers | `static_surface::index_html_is_the_shell_with_html_content_type_and_shell_security_headers` | `/index.html` returns 200, parsed UTF-8 HTML, `/docs` bytes and the shared shell header assertions, including exactly one `nosniff`. |
| StaticSurfaceTest.kt:96 | bundle directory traversal probes return JSON 404 envelopes | `static_surface::bundle_directory_traversal_probes_return_json_404_envelopes` | All five original targets give 404 and parsed JSON media type, ignoring parameters. Decoded text excludes the root div on all five and the configuration tag and doctype on the three encoded targets. |
| StaticSurfaceTest.kt:120 | SPA-owned routes serve the same shell with shell security headers | `static_surface::spa_owned_routes_serve_the_same_shell_with_shell_security_headers` | The seven original paths return 200, parsed UTF-8 HTML, `/docs` bytes and the shared shell header assertions. |
| StaticSurfaceTest.kt:139 | SPA route boundaries are 404 shell responses | `static_surface::spa_route_boundaries_are_404_shell_responses` | The eight original boundary paths return 404, `/docs` bytes and the shared shell header assertions. |

## Theme endpoint

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ThemeEndpointTest.kt:149 | $mode $method $path allows only GET with an empty 405 | `theme_endpoint::mode_method_path_allows_only_get_with_an_empty_405` | All 45 cases pass on the composed fixture. POST, PUT, DELETE, PATCH and OPTIONS on all three paths in OFF, enforced BUILTIN and enforced PROXY modes return 405 with the exact Content-Type, Allow, Cache-Control, X-Content-Type-Options and Content-Length header lists, an empty body, a parsed media type other than CSS, and no bundled or sentinel CSS byte run. |
| ThemeEndpointTest.kt:161 | $mode HEAD $path allows only GET with an empty 405 | `theme_endpoint::mode_head_path_allows_only_get_with_an_empty_405` | All nine HEAD cases pass on the composed fixture. Each of the three paths in OFF, enforced BUILTIN and enforced PROXY returns 405 with the exact Content-Type, Allow, Cache-Control, X-Content-Type-Options and Content-Length header lists, an empty body, a parsed media type other than CSS, and no bundled or sentinel CSS byte run. |
| ThemeEndpointTest.kt:171 | OFF bundled GET $path serves its complete definition or empty override | `theme_endpoint::off_bundled_get_path_serves_its_complete_definition_or_empty_override` | All three OFF bundled GET cases pass on the composed fixture. They check HTTP 200, exact Content-Type, Cache-Control and X-Content-Type-Options header lists, absent ETag and Last-Modified, and the full embedded light and dark CSS bytes or the empty custom override. |
| ThemeEndpointTest.kt:179 | OFF GET a throwing theme port keeps both response headers on the 500 | `theme_endpoint::off_get_a_throwing_theme_port_keeps_both_response_headers_on_the_500` | The OFF GET of `/_plainbase/theme-light.css` calls the injected light definition once. The composed route answers 500 with one `Cache-Control: no-store` and one `X-Content-Type-Options: nosniff` after the hop contains the injected failure. |

## Theme namespace native

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ThemeNamespaceNativeTest.kt:26 | fallbackResourceIsEmbeddedInNativeImage | `theme_namespace_native::fallback_resource_is_embedded_in_native_image` | The light fallback exists in the compiled frontend table and is nonempty. |
| ThemeNamespaceNativeTest.kt:32 | exactLightEndpointServesEmbeddedDefinition | `theme_namespace_native::exact_light_endpoint_serves_embedded_definition` | GET `/_plainbase/theme-light.css` returns 200, the parsed CSS media type (parameters ignored), and the exact embedded light definition bytes. |
| ThemeNamespaceNativeTest.kt:47 | encodedAssetTraversalCannotReachFallback | `theme_namespace_native::encoded_asset_traversal_cannot_reach_fallback` | GET `/assets/..%2F_plainbase%2Fplainbase-theme-light.css` returns a 400 JSON `invalid_path` envelope, with neither a CSS media type nor either complete fallback byte sequence. |
| ThemeNamespaceNativeTest.kt:54 | encodedFontTraversalCannotReachFallback | `theme_namespace_native::encoded_font_traversal_cannot_reach_fallback` | GET `/fonts/..%2F_plainbase%2Fplainbase-theme-dark.css` returns a 404 JSON `not_found` envelope, with neither a CSS media type nor either complete fallback byte sequence. |
| ThemeNamespaceNativeTest.kt:61 | encodedNamespaceRemainsFailClosed | `theme_namespace_native::encoded_namespace_remains_fail_closed` | GET `/%5Fplainbase/plainbase-theme-light.css` returns a 404 JSON `not_found` envelope and both exact namespace headers, with neither a CSS media type nor either complete fallback byte sequence. |
| ThemeNamespaceNativeTest.kt:69 | namespaceDotSegmentCannotReachFallback | `theme_namespace_native::namespace_dot_segment_cannot_reach_fallback` | GET `/_plainbase/%2e/plainbase-theme-light.css` returns a 404 JSON `not_found` envelope and both exact namespace headers, with neither a CSS media type nor either complete fallback byte sequence. |
| ThemeNamespaceNativeTest.kt:77 | plainFallbackNameRemainsFailClosed | `theme_namespace_native::plain_fallback_name_remains_fail_closed` | GET `/_plainbase/plainbase-theme-light.css` returns a 404 JSON `not_found` envelope and both exact namespace headers, with neither a CSS media type nor either complete fallback byte sequence. |

## Theme namespace

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| ThemeNamespaceTest.kt:190 | $method $path is fail-closed | `theme_namespace::method_path_is_fail_closed` | All 60 cases pass on the composed fixture. OFF, enforced BUILTIN and enforced PROXY each exercise GET, POST, PUT, DELETE and HEAD on all four original paths. Every response is 404 with one `Cache-Control: no-store` and one `X-Content-Type-Options: nosniff`, without a CSS media type or any complete bundled or sentinel CSS byte sequence. The non-HEAD cases also assert the parsed JSON media type and `not_found` code. |
| ThemeNamespaceTest.kt:206 | $path cannot expose fallback bytes | `theme_namespace::path_cannot_expose_fallback_bytes` | All 42 cases pass on the composed fixture, covering all 14 paths in OFF, enforced BUILTIN and enforced PROXY. Each GET excludes the CSS media type and all four full bundled or sentinel CSS byte sequences. The cases check the JSON error family and namespace headers where applicable, or the exact embedded `index.html` bytes, shell headers and expected 404 or 200. |
| ThemeNamespaceTest.kt:219 | $method $path is a namespace neighbour | `theme_namespace::method_path_is_a_namespace_neighbour` | All 168 cases pass on the composed fixture, covering all eight paths and seven methods in OFF, enforced BUILTIN and enforced PROXY. Each excludes the CSS media type and all four complete bundled or sentinel CSS byte sequences, and checks 404, one `Cache-Control: no-store` and one `X-Content-Type-Options: nosniff`. The cases other than HEAD also assert the parsed JSON media type and `not_found` code. |
| ThemeNamespaceTest.kt:239 | $method $path has its observed encoded routing family | `theme_namespace::method_path_has_its_observed_encoded_routing_family` | All 63 cases pass on the composed fixture, covering all seven methods on the three encoded paths in OFF, enforced BUILTIN and enforced PROXY. Fixture setup reads the selected frontend build input and checks its `index.html` against the embedded table. Each response has one `Cache-Control: no-store` and one `X-Content-Type-Options: nosniff`. The two encoded endpoint spellings return 200 with parsed UTF-8 CSS and the exact selected `paper.css` bytes for GET, and 405 with one `Allow: GET` for the other methods. The encoded dot-segment path returns 404 with a JSON media type and a `not_found` envelope for methods other than HEAD, which checks status and media type. |
| ThemeNamespaceTest.kt:249 | the generic sheet has exact cache policy and canonical classpath bytes | `theme_namespace::the_generic_sheet_has_exact_cache_policy_and_canonical_classpath_bytes` | All three auth modes pass on the composed fixture. GET `/plainbase-theme-generic.css` returns 200 with parsed UTF-8 CSS, one `X-Content-Type-Options: nosniff`, one `Cache-Control: no-cache`, no `ETag` or `Last-Modified`, and the exact bytes from the embedded frontend table. The selected build input and embedded table replace JVM classloader resources. |
| ThemeNamespaceTest.kt:262 | $path keeps Cache-Control absent | `theme_namespace::path_keeps_cache_control_absent` | All nine cases pass on the composed fixture. GET `/favicon.svg`, `/plainbase-logo.svg` and `/plainbase-logo-dark.svg` each return 200 without any `Cache-Control` values in OFF, enforced BUILTIN and enforced PROXY. |

## Asset sandbox media types

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| AssetSandboxTypeTest.kt | scriptable served types are sandboxed | `asset_sandbox_type::scriptable_served_types_are_sandboxed` | SVG, JS, MJS and PDF are classified as requiring the sandbox through the served media type mapping. |
| AssetSandboxTypeTest.kt | known-inert served types are NOT sandboxed (incl. the charset-appended text types) | `asset_sandbox_type::known_inert_served_types_are_not_sandboxed_incl_the_charset_appended_text_types` | All 15 filenames yield inert media types, including the charset-bearing text responses and the unknown extension. |
| AssetSandboxTypeTest.kt | an uploaded evil.html resolves to octet-stream and is therefore inert (no sandbox) | `asset_sandbox_type::an_uploaded_evil_html_resolves_to_octet_stream_and_is_therefore_inert_no_sandbox` | `evil.html` maps to octet-stream and is classified as inert. |
| AssetSandboxTypeTest.kt | a future scriptable type absent from the inert allowlist defaults to sandbox | `asset_sandbox_type::a_future_scriptable_type_absent_from_the_inert_allowlist_defaults_to_sandbox` | WASM and XML both require the sandbox when absent from the inert allowlist. |

## Asset uploads

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| AssetUploadNoHistoryTest.kt | an asset upload fires no history commit (assets are unversioned in Phase 3) | `asset_upload_no_history::an_asset_upload_fires_no_history_commit_assets_are_unversioned_in_phase_3` | Uploads the original PNG as `diagram.png` against the seeded deploy guide in a disposable copy of the demo tree. The composed route returns 201 and the injected write-history hook records zero calls. |
| frameworks/ktor/AssetUploadRouteTest.kt | a duplicate filename is 409 page_exists (no clobber); concurrent same-name uploads pick one winner | `asset_upload_route::a_duplicate_filename_is_409_page_exists_no_clobber_concurrent_same_name_uploads_pick_one_winner` | A repeat returns 409 `page_exists` with `guides/dup.png` and preserves the first bytes. Synchronized same-name requests return one 201 and one 409, and the file on disk matches either complete submitted payload. |
| frameworks/ktor/AssetUploadRouteTest.kt | a traversal/separator filename is 400 invalid_asset_request; nothing written | `asset_upload_route::a_traversal_separator_filename_is_400_invalid_asset_request_nothing_written` | All three original encoded names return 400 `invalid_asset_request`. The content-tree file count stays the same. |
| frameworks/ktor/AssetUploadRouteTest.kt | an asset whose page folder is a symlink out of root is 400 invalid_path; nothing written through it | `asset_upload_route::an_asset_whose_page_folder_is_a_symlink_out_of_root_is_400_invalid_path_nothing_written_through_it` | Replaces the indexed page folder with a link to a separate temporary directory. The upload returns one of Kotlin's allowed refusals (400, 404, or 503) and the link target stays empty. |
| frameworks/ktor/AssetUploadRouteTest.kt | the filename gate rejects control/bidi/overlong/malformed/reserved/windows-illegal/.md/_folder.yaml and accepts valid Unicode | `asset_upload_route::the_filename_gate_rejects_control_bidi_overlong_malformed_reserved_windows_illegal_md_folder_yaml_and_accepts_valid_unicode` | Fifteen filename inputs return 400 `invalid_asset_request` with no files added. All six Markdown or sidecar spellings return 400 with the file and indexed-page counts unchanged. The valid international name returns 201 and `guides/報告書.png`. |
| frameworks/ktor/AssetUploadRouteTest.kt | a multi-dot Windows reserved filename (CON.foo.png) is 400 invalid_asset_request; nothing written | `asset_upload_route::a_multi_dot_windows_reserved_filename_con_foo_png_is_400_invalid_asset_request_nothing_written` | `CON.foo.png` and `COM1.backup.bin` return 400 `invalid_asset_request` with no files added. |
| frameworks/ktor/AssetUploadRouteTest.kt | a max-length (255-byte) valid filename succeeds; the temp name no longer overflows NAME_MAX | `asset_upload_route::a_max_length_255_byte_valid_filename_succeeds_the_temp_name_no_longer_overflows_name_max` | The 255-byte filename returns 201, retains the exact PNG on disk, and serves it with status 200. |
| frameworks/ktor/AssetUploadRouteTest.kt | an over-asset-cap body is 413; a body over the write cap but under the asset cap succeeds | `asset_upload_route::an_over_asset_cap_body_is_413_a_body_over_the_write_cap_but_under_the_asset_cap_succeeds` | A streamed body one byte over the asset cap returns 413 with an advertised length of 100 or no length. The lying-length response also carries `body_too_large` and the configured `max_bytes`. Neither refusal adds a file. A body 1024 bytes over the page-write cap returns 201. |
| frameworks/ktor/AssetUploadRouteTest.kt | an unknown page id is 404 page_not_found; a shape-invalid id is 400 invalid_page_id | `asset_upload_route::an_unknown_page_id_is_404_page_not_found_a_shape_invalid_id_is_400_invalid_page_id` | The unknown UUID returns 404 `page_not_found`, and `1-1-1-1-1` returns 400 `invalid_page_id`. The content-tree file count stays the same. |
| frameworks/ktor/AssetUploadRouteTest.kt | writeAssetExclusive Unreadable (incl. fail-closed no-hardlink) is 503 content_unreadable | `asset_upload_route::write_asset_exclusive_unreadable_incl_fail_closed_no_hardlink_is_503_content_unreadable` | The injected fail-closed store outcome returns 503 `content_unreadable`, says “nothing was written”, and leaves `guides/x.png` absent. |
| frameworks/ktor/AssetUploadRouteTest.kt | writeAssetExclusive Unreadable(targetMutated=true) is an HONEST durable-but-unpublished 503, not 'nothing written' | `asset_upload_route::write_asset_exclusive_unreadable_target_mutated_true_is_an_honest_durable_but_unpublished_503_not_nothing_written` | The injected durable-but-unmirrored outcome returns 503 `content_unreadable` and says “will become reachable”. The response omits the no-write assurance. |
| frameworks/ktor/AssetUploadRouteTest.kt | the stale-page re-check read THROWING is 503 content_unreadable; nothing written | `asset_upload_route::the_stale_page_re_check_read_throwing_is_503_content_unreadable_nothing_written` | After initial indexing, an I/O error on the page's classified read returns 503 `content_unreadable` and leaves `guides/x.png` absent. |
| frameworks/ktor/AssetUploadRouteTest.kt | a served asset carries X-Content-Type-Options: nosniff | `asset_upload_route::a_served_asset_carries_x_content_type_options_nosniff` | Uploading `sniff.png` returns 201. The fixture-backed GET returns 200 with the exact header value `nosniff`. |
| frameworks/ktor/AssetUploadRouteTest.kt | an asset write never creates the parent dir; a removed page folder is 404, not recreated | `asset_upload_route::an_asset_write_never_creates_the_parent_dir_a_removed_page_folder_is_404_not_recreated` | The store returns `ParentMissing` and leaves both paths absent. Page create makes the directory. After the indexed guide folder is removed, the route returns the current Kotlin expectation, 503 `absence_unverified`, and leaves the folder absent. |
| frameworks/ktor/AssetUploadRouteTest.kt | a top-level page whose .md was deleted (folder survives) is 503 absence_unverified; no asset written | `asset_upload_route::a_top_level_page_whose_md_was_deleted_folder_survives_is_503_absence_unverified_no_asset_written` | Removes the bound `index.md` between publication and upload. The live read returns 503 `absence_unverified` with `x.png` absent. |
| frameworks/ktor/AssetUploadRouteTest.kt | an asset written but un-indexed (rebuild throws) is 503; the bytes are durable and later served | `asset_upload_route::an_asset_written_but_un_indexed_rebuild_throws_is_503_the_bytes_are_durable_and_later_served` | An armed scan faults after the write. The upload returns 503 `content_unreadable` with the original PNG on disk. After disarming and rebuilding, GET returns 200 and those bytes. |
| frameworks/ktor/AssetUploadRouteTest.kt | a retry after a written-but-unindexed upload self-heals: the Exists branch rebuilds, then 409, and the asset is now served | `asset_upload_route::a_retry_after_a_written_but_unindexed_upload_self_heals_the_exists_branch_rebuilds_then_409_and_the_asset_is_now_served` | One failed scan leaves durable PNG bytes outside the published snapshot and GET returns 404. Retrying the same upload returns 409 `page_exists` and publishes the asset without an external rebuild. GET then returns 200 and the same bytes. |

## History commit in write responses

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| HistoryWriteCommitTest.kt | a PUT edit in Git mode reports the save's real commit SHA, equal to the new HEAD | `history_write_commit::a_put_edit_in_git_mode_reports_the_saves_real_commit_sha_equal_to_the_new_head` | Seeds real Git history with the unedited demo guide, then sends the original Markdown suffix and quoted content hash. PUT returns 200 and a lowercase 40- or 64-digit hex commit equal to HEAD from the Git oracle. |
| HistoryWriteCommitTest.kt | a POST create in Git mode reports the create's real commit SHA, equal to the new HEAD | `history_write_commit::a_post_create_in_git_mode_reports_the_creates_real_commit_sha_equal_to_the_new_head` | Posting `Git Created` in `docs/guides` returns 201 and a lowercase 40- or 64-digit hex commit equal to HEAD from the Git oracle. |

## Markdown preview

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/PreviewRouteTest.kt | preview carries absolute occurrence ranges for broken reference links without changing source blocks | `preview_route::preview_carries_absolute_occurrence_ranges_for_broken_reference_links_without_changing_source_blocks` | The BOM, mixed line endings, accented title and emoji precede the link. A 200 response gives an absolute range that selects `[first][missing]` from the original UTF-8 bytes, keeps `data-pb-src`, and identifies `not-present.md` as the target. |
| frameworks/ktor/PreviewRouteTest.kt | preview renders the body, allocates heading ids, and escapes raw HTML (§C3 sanitization) | `preview_route::preview_renders_the_body_allocates_heading_ids_and_escapes_raw_html_c3_sanitization` | A 200 response renders `id="hi"` and the escaped script tag, with no raw script tag. The only heading is `hi`, level 1, with text `Hi`. |
| frameworks/ktor/PreviewRouteTest.kt | preview html is byte-identical to GET …/html for index-independent content (single-renderer) | `preview_route::preview_html_is_byte_identical_to_get_html_for_index_independent_content_single_renderer` | The indexed `parity.md` and preview receive the same link-free bytes and produce byte-identical HTML. |
| frameworks/ktor/PreviewRouteTest.kt | preview rewrites a link to an existing page and marks a link to a missing page inert | `preview_route::preview_rewrites_a_link_to_an_existing_page_and_marks_a_link_to_a_missing_page_inert` | With the embedded frontend fixture and the bound demo guide, a 200 response contains `/docs/guides/deploy-guide` and a `data-pb-link-error` marker for the missing target. |
| frameworks/ktor/PreviewRouteTest.kt | a %2F-encoded ?path= resolves a relative link against the buffer's folder (eager-decode fix) | `preview_route::a_2f_encoded_path_resolves_a_relative_link_against_the_buffers_folder_eager_decode_fix` | `guides%2Fpreview.md` renders 200, resolves the sibling to `"/docs/guides/getting-started"`, and emits no broken-link marker. |
| frameworks/ktor/PreviewRouteTest.kt | preview is read-only: no file written, no snapshot swap, the page still reads its old bytes | `preview_route::preview_is_read_only_no_file_written_no_snapshot_swap_the_page_still_reads_its_old_bytes` | A 200 response for an unsaved buffer leaves the regular-file count, deploy-guide bytes, and the page GET's `content_hash` and `markdown` unchanged. |
| frameworks/ktor/PreviewRouteTest.kt | an over-cap preview body is 413 body_too_large (lying length and streamed) | `preview_route::an_over_cap_preview_body_is_413_body_too_large_lying_length_and_streamed` | A stream one byte above the write cap returns 413 with either an advertised length of 100 or no length. The lying-length response also carries `body_too_large` and the configured `max_bytes`. |
| frameworks/ktor/PreviewRouteTest.kt | a preview without text/markdown is 415 unsupported_media_type | `preview_route::a_preview_without_text_markdown_is_415_unsupported_media_type` | A JSON request returns 415 `unsupported_media_type`. A `text/plain` request returns 415. |
| frameworks/ktor/PreviewRouteTest.kt | no preview golden exists in the forever suite (preview is private/non-contractual) | `preview_route::no_preview_golden_exists_in_the_forever_suite_preview_is_private_non_contractual` | The shared forever REST golden directory has zero entries beginning with `preview-` or `asset-`. |

## Write authorization order and conditional PUT

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| frameworks/ktor/WriteAuthzOrderAndAuditOnceTest.kt | denied anonymous naming ?root=ghost gets 401 (deferred registration), never 404/invalid_root | `write_authz_order_and_audit_once::denied_anonymous_naming_root_ghost_gets_401_deferred_registration_never_404_invalid_root` | In enforced mode all five requests with the well-formed, unregistered `ghost` root return 401. The final audit contains exactly three denied rows. |
| frameworks/ktor/WriteAuthzOrderAndAuditOnceTest.kt | a MALFORMED root slug is answered pre-auth (400 invalid_root), the sole exception | `write_authz_order_and_audit_once::a_malformed_root_slug_is_answered_pre_auth_400_invalid_root_the_sole_exception` | The anonymous GET with `root=a/b` returns 400. The Kotlin test checks the status only. |
| frameworks/ktor/WriteAuthzOrderAndAuditOnceTest.kt | a denied bare PUT of a FAKE-ambiguous id is 401, NEVER 409 (auth gate before the ambiguity throw) | `write_authz_order_and_audit_once::a_denied_bare_put_of_a_fake_ambiguous_id_is_401_never_409_auth_gate_before_the_ambiguity_throw` | The resolver and absence classifier both see the fake live claimants `docs` and `notes`. The anonymous unpinned PUT returns 401. |
| nativeTest/frameworks/ktor/WriteRouteNativeTest.kt | put writes on a matching If-Match and conflicts on a stale one, natively | `write_route_native::put_writes_on_a_matching_if_match_and_conflicts_on_a_stale_one_natively` | GET returns 200 with an ETag. A matching PUT returns 200 with a primitive `content_hash`. Reusing the original ETag gives 409 with `conflict` and `content_changed`. The behavior runs as a normal Rust integration test after retiring the JVM native-image tier. |

## Page PUT validation

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/ktor/WriteRouteTest.kt | an unknown shape-valid id is 404 page_not_found; a shape-invalid id is 400 invalid_page_id | `write_route::an_unknown_shape_valid_id_is_404_page_not_found_a_shape_invalid_id_is_400_invalid_page_id` | The unknown canonical UUID returns 404 `page_not_found`. `1-1-1-1-1` returns 400 `invalid_page_id`. |
| frameworks/ktor/WriteRouteTest.kt | a hex-32 no-hyphen id is 400 invalid_page_id on PUT and on GET (the shared canonical gate) | `write_route::a_hex_32_no_hyphen_id_is_400_invalid_page_id_on_put_and_on_get_the_shared_canonical_gate` | Removing the hyphens from the bound deploy-guide UUID yields 400 `invalid_page_id` on both methods. |
| frameworks/ktor/WriteRouteTest.kt | a missing, garbage, or short If-Match is 400 invalid_base_hash; a shape-valid non-matching hash is NOT 400 | `write_route::a_missing_garbage_or_short_if_match_is_400_invalid_base_hash_a_shape_valid_non_matching_hash_is_not_400` | A missing header returns 400 `invalid_base_hash`. Garbage, a short quoted tag and an unquoted current hash also return 400. A quoted all-zero hash with a changed buffer reaches the drift check and returns 409. |
| frameworks/ktor/WriteRouteTest.kt | a PUT without text/markdown is 415 unsupported_media_type | `write_route::a_put_without_text_markdown_is_415_unsupported_media_type` | A PUT with the current quoted hash and original bytes but `text/plain` returns 415 `unsupported_media_type`. |
