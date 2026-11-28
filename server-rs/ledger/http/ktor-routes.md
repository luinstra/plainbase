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
| TypedPageCreateTest.kt | omitted and explicit null type retain exact legacy bytes including reserved filenames | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | omitted and null type preserve legacy noncharacters and separators through real HTTP creation | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | human typed creation rejects actual reserved title and slug filenames and accepts the custom-slug remedy | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | typed punctuation Unicode and numeric-looking values are string scalars with verbatim bodies | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | invalid typed inputs return the frozen 400 code and name the actual validation field without writes | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | invalid typed agent inputs cannot mint a page id or file a degraded proposal | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | escaped JSON surrogate pairs succeed and UTF-8 preserves astral metadata and body | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | typed composition is capped after the added line and accepts the exact byte boundary | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| TypedPageCreateTest.kt | independent oracle discriminates the legacy nonprintable output from valid typed composition | deferred | Needs unported HTTP page-create route/harness and/or independent YAML parser; composer/validator-only bytes and rejection cases are covered by the JVM differential, not claimed as this end-to-end test |
| CreateApplyDifferentialTest.kt | a legacy direct POST-create and degrade->approve create produce byte-identical on-disk bytes | `create_apply_differential::a_legacy_direct_post_create_and_degrade_approve_create_produce_byte_identical_on_disk_bytes` | Identical requests with the type omitted exercise enforced editor direct create (201), COMMIT agent degradation (202) and admin approval (200) in isolated roots with matching deterministic IDs. The stored proposal bytes match the direct file before approval, the path is absent until approval, and both final files match byte for byte. |
| CreateApplyDifferentialTest.kt | a Reference direct POST-create and degrade->approve create produce byte-identical on-disk bytes | `create_apply_differential::a_reference_direct_post_create_and_degrade_approve_create_produce_byte_identical_on_disk_bytes` | The same enforced flows and byte assertions pass with the explicit type. The independent YAML reader finds `Reference` in the approved file's header. |
| FrontmatterExtractionTest.kt | composeDocument escapes newline/CR/tab in a scalar so the reader round-trips it EXACTLY | `index_frontmatter::compose_document_escapes_newline_cr_tab_in_a_scalar_so_the_reader_round_trips_it_exactly` | Ported in plainbase-testkit with the original inputs and exact title and slug assertions through the composer and page frontmatter reader. |
| WriteRouteCreateTest.kt | a POST creates a page at the §A4 path with composed frontmatter + body; 201 + content_hash + ETag | `write_route_create::a_post_creates_a_page_at_the_a4_path_with_composed_frontmatter_body_201_content_hash_etag` | Returns 201 with a quoted ETag matching the response hash and no warning. The original `guides/new-page.md` bytes hash to the same value. The lossily decoded text contains the seeded ID, quoted title and body. |
| WriteRouteCreateTest.kt | the created page reads back by its seeded id: path, materialized id, title, body | `write_route_create::the_created_page_reads_back_by_its_seeded_id_path_materialized_id_title_body` | POST returns 201. GET by the first injected ID returns 200, the expected path and title, `id_materialized` with primitive text `true`, the frontmatter ID and the expected Markdown body substring. |
| WriteRouteCreateTest.kt | an adversarial title composes to valid YAML and the served title equals what was sent | `write_route_create::an_adversarial_title_composes_to_valid_yaml_and_the_served_title_equals_what_was_sent` | All 11 original titles survive POST and GET by the seeded ID, including quotes, backslashes and Unicode. |
| WriteRouteCreateTest.kt | a supplied slug drives the filename and the canonical url/slug | `write_route_create::a_supplied_slug_drives_the_filename_and_the_canonical_url_slug` | Creates `guides/short.md`. Reading by the seeded ID returns slug `short` and a canonical URL ending in `short`. |
| WriteRouteCreateTest.kt | a create whose composed document exceeds the cap is 413 body_too_large; nothing written | deferred | Needs the unported page-create route (`page_create_routes.rs` is a stub) and RestHarness; the cap applies to the composed document size |
| WriteGoldenTest.kt | write-post-ok.json: a 201 create returns {id, url, content_hash, commit:null}; warning ABSENT | deferred | Needs the unported page-create route, RestHarness and REST goldens; the golden's content_hash is over the composed bytes |
| WriteGoldenTest.kt | write-post-ok-unicode.json: a 201 create's url is the slugified urlPath, NOT the raw on-disk path | deferred | Needs the unported page-create route, RestHarness and REST goldens; the golden's content_hash is over the composed bytes |
| WriteRouteCreateNativeTest.kt | post creates a page and the created page reads back, natively | deferred | Needs the unported page-create and page-read routes and native REST services. Reads the composed title back through the route using the ported `FrontmatterReader`. |
| WriteRouteCreateNativeTest.kt | typed POST decodes its optional field and preserves astral metadata natively | deferred | Needs the unported page-create and page-read routes and native REST services. Reads the composed type back using the ported `FrontmatterReader` and checks the validator's body refusal through the route. |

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
| n/a | Rust-only enforced anonymous Markdown permalink | `rest_redirect::enforced_anonymous_markdown_permalink_returns_401` | Requests a live page's bare permalink with `Accept: text/markdown` and no credentials. Enforced builtin auth gives 401 `unauthorized` with `Authentication required`. |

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
