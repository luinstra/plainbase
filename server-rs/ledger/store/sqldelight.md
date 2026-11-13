# Ledger: store/sqldelight

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/` that exercises this unit.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | a known UUID encodes to exactly its msb\|\|lsb big-endian 16 bytes | `page_id_column_adapter::tests::a_known_uuid_encodes_to_exactly_its_msb_lsb_big_endian_16_bytes` | Ported with the same UUID and expected 16 bytes. |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | encode equals msb\|\|lsb for arbitrary UUIDs and decode(encode) is the identity | `page_id_column_adapter::tests::encode_equals_msb_lsb_for_arbitrary_uuids_and_decode_encode_is_the_identity` | Ported as 1000 proptest cases over two arbitrary signed 64-bit halves; expected bytes are their big-endian concatenation. Kotlin specifies no seed; concrete random samples differ. |
| frameworks/sqldelight/InstallationOriginTest.kt | required username key must be global rather than partial uniqueness partial=false | deferred | Round 2: requires DatabaseFactory, InstallationOriginInspector, OriginInspection and the origin filesystem harness. The direct descriptor case is covered by a Rust-only test. |
| frameworks/sqldelight/InstallationOriginTest.kt | required username key must be global rather than partial uniqueness partial=true | deferred | Same unported origin-inspection harness; the direct descriptor case is covered by a Rust-only test. |
| frameworks/sqldelight/InstallationOriginTest.kt | every current required table and the version specific unique identity key are structural admission requirements | deferred | Round 2: requires DatabaseFactory and InstallationOriginInspector. Rust-only descriptor checks cover each missing current table and the obsolete id-only unique key without claiming inspector parity. |
| frameworks/sqldelight/InstallationOriginTest.kt | required schema matches every committed version and accepts its genuine migration to current | deferred | Descriptor checks are covered over all 18 real copies, but genuine migrations and origin inspection require unported DatabaseFactory and InstallationOriginInspector. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema meta-only without mutation | deferred | Round 2: unported DatabaseFactory, InstallationOriginInspector and origin filesystem harness. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema missing-id-map without mutation | deferred | Same unported origin-inspection and filesystem harness. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema marked-missing-users without mutation | deferred | Same unported origin-inspection and filesystem harness. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema mismatched-version without mutation | deferred | Same unported origin-inspection and filesystem harness. |
| frameworks/sqldelight/InstallationOriginTest.kt | closed WAL without sidecars refuses origin and marked topology while rollback reads known bound roots | deferred | Round 2: unported origin inspector, topology inspection and fresh-database initialization. |
| frameworks/sqldelight/InstallationOriginTest.kt | read-only inspection refuses incomplete invalid and unknown format headers before the open callback | deferred | Round 2: unported origin inspector and filesystem/header validation. |
| frameworks/sqldelight/InstallationOriginTest.kt | read-only inspection rechecks identity header and sidecars after fixture-authored callback changes | deferred | Round 2: unported origin inspector and filesystem identity/sidecar harness. |
| frameworks/sqldelight/InstallationOriginTest.kt | topology inspection reads marked bindings on one readonly connection without changing database identity | deferred | Round 2: unported origin/topology inspector and DatabaseFactory. |
| frameworks/sqldelight/InstallationOriginTest.kt | topology inspection refuses absent unmarked unsupported malformed aliases and sidecars without migration | deferred | Round 2: unported topology inspector and filesystem alias/sidecar validation. |
| frameworks/sqldelight/InstallationOriginTest.kt | partial invalid unsupported and raced-away metadata never establishes legacy or recreates a database | deferred | Round 2: unported origin inspector and its open-race callback. |
| frameworks/sqldelight/InstallationOriginTest.kt | fresh schema origin pair and version commit atomically and failed initializers close | deferred | Round 2: unported DatabaseFactory fresh-file allocation and initialization stages. |
| frameworks/sqldelight/InstallationOriginTest.kt | existing-file modes distinguish absent sidecars zero files and supported unmarked baselines without migration | deferred | Round 2: unported origin inspector, DatabaseFactory and filesystem harness. |
| frameworks/sqldelight/InstallationOriginTest.kt | roots-only inspection preserves a real hot journal and writer-owned inspection recovers it without migrating | deferred | Round 2: unported origin inspector and hot-journal subprocess/lock harness. |
| frameworks/sqldelight/InstallationOriginTest.kt | writer inspection sees committed WAL origin and readonly sidecar refusal preserves files | deferred | Round 2: unported origin inspector, DatabaseFactory and concurrent WAL harness. |
| nativeTest frameworks/cli/ProvisionDatabaseNativeTest.kt | actual xerial inspection accepts complete current schema and refuses a missing required table without writes | deferred | Its Indeterminate result is `InstallationSchema.matches` refusing the dropped `id_map`, observed through `DatabaseFactory.createDriver` and `InstallationOriginInspector.inspect`, both unported (one-line stubs in `database_factory.rs` and `installation_origin.rs`). The direct descriptor case is covered by `every_current_table_and_the_version_specific_unique_identity_key_are_required`. |

No Kotlin tests are marked not applicable. No column adapter tests were found under nativeTest; the one nativeTest that asserts schema admission is the deferred `ProvisionDatabaseNativeTest` row above.
SqlDelightIdMapRepositoryTest and SearchRetirementQueriesNativeTest use the PageId adapter to supply fixtures for
repository/query assertions, so they are not adapter test rows.

Rust-only checks:

- `page_id_column_adapter::tests::decoding_rejects_every_wrong_blob_length_with_the_domain_error`
- `proposal_id_column_adapter::tests::proposal_ids_use_big_endian_blobs_and_reject_corrupt_lengths`
- `tree_path_column_adapter::tests::text_paths_decode_through_validation_and_encode_as_canonical_nfc`
- `root_name_column_adapter::tests::root_names_round_trip_as_validated_slugs_and_refuse_corrupt_rows`
- `installation_schema::tests::every_committed_schema_copy_matches_its_descriptor_and_only_current_matches_18`
- `installation_schema::tests::schema_17_stamped_18_is_refused`
- `installation_schema::tests::unsupported_versions_are_refused_without_querying_the_schema`
- `installation_schema::tests::every_current_table_and_the_version_specific_unique_identity_key_are_required`
- `installation_schema::tests::required_username_uniqueness_is_global_and_quoted_index_names_are_supported`
- `installation_schema::tests::extra_unique_keys_and_expression_keys_are_refused_but_partial_keys_are_ignored`
- `installation_schema::tests::admission_checks_column_order_type_nullability_and_primary_key_position`
- `installation_schema::tests::admission_ignores_row_integrity_extra_tables_and_nonunique_indexes`
- `installation_schema::tests::index_direction_and_collation_are_not_admission_requirements`
- `installation_schema::tests::schema_query_failures_keep_the_sql_source_in_a_store_error`
