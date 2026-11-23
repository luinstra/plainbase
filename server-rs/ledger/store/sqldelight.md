# Ledger: store/sqldelight

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/` that exercises this unit.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | a known UUID encodes to exactly its msb\|\|lsb big-endian 16 bytes | `page_id_column_adapter::tests::a_known_uuid_encodes_to_exactly_its_msb_lsb_big_endian_16_bytes` | Ported with the same UUID and expected 16 bytes. |
| frameworks/sqldelight/PageIdColumnAdapterTest.kt | encode equals msb\|\|lsb for arbitrary UUIDs and decode(encode) is the identity | `page_id_column_adapter::tests::encode_equals_msb_lsb_for_arbitrary_uuids_and_decode_encode_is_the_identity` | Ported as 1000 proptest cases over two signed 64-bit halves, explicitly sampling MIN, MAX, 0, 1 and -1 as well as arbitrary values. every_pair_of_long_edges_keeps_its_big_endian_bits checks all 25 edge pairs from the counted external fixture; expected bytes are the big-endian concatenation. Kotlin specifies no seed; concrete random samples differ. |
| frameworks/sqldelight/InstallationOriginTest.kt | required username key must be global rather than partial uniqueness partial=false | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | required username key must be global rather than partial uniqueness partial=true | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | every current required table and the version specific unique identity key are structural admission requirements | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | required schema matches every committed version and accepts its genuine migration to current | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema meta-only without mutation | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema missing-id-map without mutation | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema marked-missing-users without mutation | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | ordinary inspection refuses incomplete supported schema mismatched-version without mutation | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | closed WAL without sidecars refuses origin and marked topology while rollback reads known bound roots | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | read-only inspection refuses incomplete invalid and unknown format headers before the open callback | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | read-only inspection rechecks identity header and sidecars after fixture-authored callback changes | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | topology inspection reads marked bindings on one readonly connection without changing database identity | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | topology inspection refuses absent unmarked unsupported malformed aliases and sidecars without migration | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | partial invalid unsupported and raced-away metadata never establishes legacy or recreates a database | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | fresh schema origin pair and version commit atomically and failed initializers close | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | existing-file modes distinguish absent sidecars zero files and supported unmarked baselines without migration | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | roots-only inspection preserves a real hot journal and writer-owned inspection recovers it without migrating | not applicable | dropped by the 2026-11-13 ruling. |
| frameworks/sqldelight/InstallationOriginTest.kt | writer inspection sees committed WAL origin and readonly sidecar refusal preserves files | not applicable | dropped by the 2026-11-13 ruling. |
| nativeTest frameworks/cli/ProvisionDatabaseNativeTest.kt | actual xerial inspection accepts complete current schema and refuses a missing required table without writes | not applicable | dropped by the 2026-11-13 ruling. |
| nativeTest frameworks/cli/ProvisionDatabaseNativeTest.kt | fresh initializer and existing-file JDBC modes close and preserve origin | not applicable | dropped by the 2026-11-13 ruling. |

Origin-inspection and fresh-provisioning tests are not applicable: dropped by the 2026-11-13 ruling.
Direct InstallationSchema descriptor tests remain covered by the Rust-only checks below. No column adapter tests were found under nativeTest.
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
- `sq::tests::pooled_connection_keeps_all_app_statements_cached`
- `sq::tests::statement_boundaries_ignore_comments_and_quoted_semicolons`: six executable fixture statements plus
  a comment-only body. Line/block comments and SQLite's four quoting forms cannot end a statement early. A label-shaped line inside a body comment cannot add a query.
- `page_id_column_adapter::tests::every_pair_of_long_edges_keeps_its_big_endian_bits`: all 25 pairs of five explicit
  signed-long edges. Reversing the encoded halves' byte order fails this test.

Schema copies use tempfile's automatically removed directories, independent of Cargo's target path. `schema_copies_are_independent_and_removed_on_drop` checks two copies and cleanup; disabling automatic cleanup fails its directory-removal assertion.
The old target-relative directory and test-purpose prefixes are absent. The shared AppDb fixture is named
`plainbase-store-test-appdb`, describing the resource under test.

## Stored identity read audit

Kotlin's DatabaseFactory installs PageId/ProposalId byte adapters and RootName/TreePath string adapters.
SQLDelight's JDBC cursor and the raw search/discussion JDBC readers use getBytes/getString before validation.
Old Kotlin writes use their canonical classes, but a hand-edited database can contain another class. BLOB affinity
preserves TEXT/numeric values; TEXT affinity converts numeric values to TEXT but preserves BLOB values. Therefore
every selected user-data identity below must coerce before decoding. These paths already use the shared readers.

| Reader and selected identity columns | Conversion and execution evidence |
| --- | --- |
| IdMap: id_map.id; retired_binding.id; confirmation tombstone_id; identity_issue.page_id; roots and issue other_root; paths and other_path | xerial_required_bytes/text. `every_selected_read_site_coerces_values_without_changing_sql_predicates`, `wrong_storage_classes_are_coerced_at_repository_read_sites`, and `xerial_coercions_match_the_frozen_jdbc_oracle` in sql_delight_id_map_repository. Empty issue page_id retains its sentinel meaning. |
| DirtyPage: id, root, path, including list and point reads | named_bytes/text. `wrong_storage_classes_coerce_as_xerial_does_before_every_column_adapter` in sql_delight_dirty_page_repository. |
| UrlAlias: id, root, target_root, path in find/list/shadow reads | named_bytes/text. `wrong_storage_classes_coerce_as_xerial_does_before_every_column_adapter` in sql_delight_url_alias_repository. |
| PageCheckpoint: id, root, nullable url_path | named_bytes/text and xerial_text. `wrong_storage_classes_coerce_as_xerial_does_and_a_repeated_key_keeps_its_first_position_with_the_last_value` in sql_delight_page_checkpoint_repository. |
| Retirement: selected id_map id/root/path; observations root; git checkpoint head | column_bytes/text. `jdbc_column_coercions_match_the_twelve_case_jvm_corpus` in sql_delight_retirement_repository. Observation and epoch counters use column_long, not UUID adapters. |
| RootTopology: current-binding id/root/path; topology root/binding and serialized at_risk identities | stored_bytes/text. `xerial_storage_class_coercions_apply_before_every_column_adapter`. JSON identities are validated after text coercion; wrong JSON value types return errors rather than receiving SQLite coercion inside JSON. |
| Proposal: proposal id, nullable page_id, root, target_path; author/approver issuer and external_id | shared stored_bytes, named_text and xerial_text through SqlRow. `jdbc_wrong_storage_class_conversions_match_the_xerial_oracle`. |
| API token: id, issuer, external_id; audit: id, issuer, external_id, resource | xerial_required_text/xerial_text. `wrong_storage_classes_are_coerced_like_xerial_at_every_token_read_site` and `wrong_storage_classes_are_coerced_like_xerial_in_audit_rows`. |
| User: id; session: token_hash, user_id; setup token: token_hash, nullable user_id; role: issuer, external_id | named_bytes/text and xerial_text. `user_reads_coerce_wrong_storage_classes_like_xerial`, `session_reads_coerce_text_csrf_and_blob_identity_and_touch_keeps_fractional_millisecond_carry`, `setup_reads_coerce_blob_purpose_and_numeric_user_id_and_reject_unknown_purpose`, `role_reads_coerce_blob_text_and_reject_unknown_enum_names`, plus the shared `column_coercions_match_the_pinned_xerial_oracle`. |
| Search: search_page and section_doc page_id/root; primary/trigram hit page_id/root/heading_id | named_bytes/text and xerial_text. `wrong_storage_classes_decode_as_xerial_coerces_them` in fts5_search_provider. |
| Discussion: discussion id/root/nullable page_id/page_path; discussion_entry id/root/name; ids cursor | column_text and optional_text. `stored_values_use_jdbc_coercion_and_invalid_identities_keep_decode_errors` in jdbc_discussion_rows. Discussion UUIDs are text, unlike app/search PageId BLOBs. |

Point-query predicates retain SQLite equality and binding classes, as Kotlin does. A BLOB-bound UUID does not match a
TEXT-stored UUID, and TEXT-bound roots do not match BLOB roots. This makes those particular point rows unselected,
not a reason to reject the same stored value when a list or another predicate selects it. The IdMap read-site test
pins both selected coercions and these unselected cases. No remaining strict user-data ID read was found.
InstallationSchema's PRAGMA names/types and SearchDb's sqlite_master names are SQLite-produced TEXT metadata, not
stored content identities; strict reads there cannot encounter an alternate class through ordinary SQL DDL.

`sqldelight::rows` is the single private implementation of StoreError conversion, xerial byte/text/long coercion
and epoch-millisecond conversion. All four former error-helper sites and all repositories use it. SearchDb metadata
now delegates its remaining duplicated getString conversion to optional_text too. NULL policies and source-preserving
error messages stay unchanged; oracle, NULL, fractional-instant, negative-millisecond and metadata-format tests cover
those boundaries. `tokens-audit/coercions.sql` already correctly states that TEXT affinity stores 42.5 as TEXT.

`drop_shadowed_takes_the_write_lock_even_when_the_alias_is_absent` already pins a write checkout with an independent
file-backed BEGIN IMMEDIATE holder. Replacing write with autocommit makes it fail on Ok(None), proving that a bare
read cannot pass. `checkout_and_row_step_failures_warn_and_discard_the_entire_checkpoint` now injects an opener error
and a two-row SQL view whose second step fails. It proves the first step succeeds, the second is an SQLite error,
the load is empty and exactly one warning retains each cause. Making checkout failures unwrap panics; swallowing
the stepping error returns a partial checkpoint and fails the same test.

Cross-adapter tests and helpers are private and Fixture no longer has an unused Default implementation. The
wrapping subtraction explains the two revocations. log_phase releases through a Drop guard, including setup unwind;
`cross_adapter::a_release_guard_sends_on_setup_unwind` fails with Disconnected when that guard's send is removed.

One row per assigned Kotlin test. File names identify the JVM or native source set by class name.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| SqliteBusyBeginImmediateTest.kt | stock SQLDelight driver should report SQLITE_BUSY for the same race | not applicable | SQLDelight's stock JVM driver has no Rust counterpart and the public AppDb API deliberately offers no DEFERRED mode. Rust-only `cross_adapter::deferred_read_to_write_promotion_reports_busy_without_waiting_for_the_holder` uses the same file-backed SQLite race, ids, paths and 3000 ms budget to show DEFERRED read-to-write promotion returns DatabaseBusy within 200 ms while the holder remains locked. This control is not a Rust IdMap.bind execution. The Kotlin row's purpose, showing the positive harness can observe the deferred-promotion defect, holds on the Rust positive row: with `BEGIN DEFERRED` in place of `BEGIN IMMEDIATE` in `AppDb::write`, `cross_adapter::a_file_backed_bind_waits_for_a_real_writer_in_the_native_image` fails because the binder runs BEGIN DEFERRED, three reads and the DELETE, then rolls back, all inside the 200 ms held window (validator drill, 2026-11-13, edited back). |
| SqliteBusyBeginImmediateNativeTest.kt | a file-backed bind waits for a real writer in the native image | `cross_adapter::a_file_backed_bind_waits_for_a_real_writer_in_the_native_image` | Ported with the same holder/contender paths and ids on independent file connections and the 3000 ms budget. Statement trace observes the binder at BEGIN IMMEDIATE, with no later statement during the 200 ms held window; release allows bind to return Bound and both bindings survive. |
| SqliteBusyBeginImmediateNativeTest.kt | a failed begin leaves the same native worker transaction clean | `begin_immediate_sqlite_driver::tests::a_failed_begin_leaves_the_same_native_worker_transaction_clean` | ported raw-SQL recovery row: same 3000 ms budget, paths, ids and rollback probe. The busy failure is asserted as rusqlite's `DatabaseBusy` code where Kotlin matches xerial's `[SQLITE_BUSY]` message text. Holder is a second real file connection; both worker transactions run on the test thread. |
| BeginImmediateSqliteDriverRecoveryTest.kt | should clean up when the opened BEGIN statement throws from close on threaded manager | `begin_immediate_sqlite_driver::tests::should_clean_up_when_the_opened_begin_statement_throws_from_close_on_threaded_manager` | Ported on real file SQLite with the same writes, body exclusion and rollback probes. One physical open supplies the failed BEGIN. Rollback completes before the lease returns to the pool, and later transactions reuse that handle. A successful close count of one proves the handle closed at explicit shutdown. The test separately checks fixture directory removal. Kotlin observes JDBC prepare and threaded-close events, while Rust observes the SQLite transaction and lease boundaries. |
| BeginImmediateSqliteDriverRecoveryTest.kt | should clean up when the opened BEGIN statement throws from close on static manager | `begin_immediate_sqlite_driver::tests::should_clean_up_when_the_opened_begin_statement_throws_from_close_on_static_manager` | Ported with both the memory variant and a file backing one persistent handle. Both retain the same ids, paths, synthetic late finalization failure and rollback probes. The file-backed case checks that the same clean handle serves the next transaction and bare reads. A successful close count of one proves the handle closed at shutdown. The test separately checks fixture directory removal. |
| AppDbMigrationTest.kt | v2 baseline migrates to current: page_search dropped, checkpoint/dirty_page/api_tokens/subject_role/audit_log/users/sessions/setup_tokens/proposals created | `database_factory::tests::v2_baseline_migrates_to_current_page_search_dropped_checkpoint_dirty_page_api_tokens_subject_role_audit_log_users_sessions_setup_tokens_proposals_created` | Opens the stamped committed v2 baseline through the factory. Writes the original checkpoint through the labelled insert and column adapters, writes the other eight rows through the repositories, and reads all nine back through the repositories. Checks v18 and the removal of page_search. |
| AppDbMigrationTest.kt | v10 baseline migrates to v11 preserving EVERY affected table's data, all rows stamped root='main' | `database_factory::tests::v10_baseline_migrates_to_v11_preserving_every_affected_tables_data_all_rows_stamped_root_main` | Migrates the six seeded tables through v18. Checks exactly one binding and one alias before the upserts. Checks typed rows and the issue sentinel, dirty-page index replacement, cross-root duplicates and the same-root refusal. |
| AppDbMigrationTest.kt | v14 baseline migrates to v15: three PKs re-key to (root, id), url_alias.target_root backfilled from the id's REAL root | `database_factory::tests::v14_baseline_migrates_to_v15_three_pks_re_key_to_root_id_url_alias_target_root_backfilled_from_the_ids_real_root` | Checks the seeded rows, both alias backfill sources, and both the allowed and refused plain INSERTs for all three composite keys. |
| AppDbMigrationTest.kt | v15 baseline migrates to v16: the retired_binding_id index is created, rows/schema otherwise unchanged | `database_factory::tests::v15_baseline_migrates_to_v16_the_retired_binding_id_index_is_created_rows_schema_otherwise_unchanged` | Checks the seeded id's retired claimant and the named index after migration through v18. |
| AppDbMigrationTest.kt | v16 baseline migrates to v17: id_map re-keys to UNIQUE(id, root), the row survives, a cross-root duplicate id is INSERTABLE | `database_factory::tests::v16_baseline_migrates_to_v17_id_map_re_keys_to_unique_id_root_the_row_survives_a_cross_root_duplicate_id_is_insertable` | The committed v16 schema keeps the original rooted binding and admits the same id and path in another root. |
| AppDbMigrationTest.kt | v17 baseline migrates to v18: root_observation gains binding_epoch defaulting 0, and the column increments | `database_factory::tests::v17_baseline_migrates_to_v18_root_observation_gains_binding_epoch_defaulting_0_and_the_column_increments` | Checks the zero default, the labeled increment statement and the unchanged observation token. |
| AppDbMigrationTest.kt | an interrupted migration rolls back whole: the DB stays intact at v10 and a retry after fixing succeeds | `database_factory::tests::an_interrupted_migration_rolls_back_whole_the_db_stays_intact_at_v10_and_a_retry_after_fixing_succeeds` | Injects the same NULL stage during the fifth v10 rebuild. Checks the original schema, data, version and file bytes, including zero leftover tables matching `LIKE '%_v11'`. Repairs the row and retries through the factory, then checks that exactly one binding survived. |
| AppDbMigrationTest.kt | a HEALTHY install upgrades to v14 with an EMPTY limbo set - #22, the boot boundary the schema rows cannot prove | `migrated_index_boot::a_healthy_install_upgrades_to_v14_with_an_empty_limbo_set_22_the_boot_boundary_the_schema_rows_cannot_prove` | Copies and seeds the committed v13 snapshot before opening it through DatabaseFactory. The first real rebuild preserves the on-disk page ID, retires no bindings, leaves primary-root limbo empty, and records the baseline HEAD. |
| AppDbMigrationNativeTest.kt | a v10 database migrates to the current schema in-image with every row stamped main and UNIQUE(id, root) enforced | `database_factory::tests::a_v10_database_migrates_to_the_current_schema_in_image_with_every_row_stamped_main_and_unique_id_root_enforced` | Uses the original minimal legacy DDL and seed values on real bundled SQLite. Checks exactly one binding and one alias before the upserts. Checks typed rooted reads, all three composite keys and binding uniqueness. |
| AppDbMigrationNativeTest.kt | a v16 database migrates to v17 in-image - the row survives and a cross-root duplicate id becomes INSERTABLE | `database_factory::tests::a_v16_database_migrates_to_v17_in_image_the_row_survives_and_a_cross_root_duplicate_id_becomes_insertable` | Uses the original minimal two-table schema and checks both rooted bindings on real bundled SQLite. |
| AppDbMigrationNativeTest.kt | a v17 database migrates to v18 in-image - root_observation gains binding_epoch defaulting 0 and it increments | `database_factory::tests::a_v17_database_migrates_to_v18_in_image_root_observation_gains_binding_epoch_defaulting_0_and_it_increments` | Uses the original minimal table and checks typed epoch reads, the increment and the unchanged observation token. |
| SchemaDowngradeGuardTest.kt | migrateOrClose throws the downgrade guard and closes the handle EXACTLY once | `database_factory::tests::migrate_or_close_throws_the_downgrade_guard_and_closes_the_handle_exactly_once` | Records the cleanup call and physical connection close through the AppDb initialization seam. Checks the typed refusal, exact message and closed lease state. |
| SchemaDowngradeGuardTest.kt | migrateOrClose preserves the migration failure when the acquired driver close also fails | `database_factory::tests::migrate_or_close_preserves_the_migration_failure_when_the_acquired_driver_close_also_fails` | Closes the real handle and injects a cleanup error. Checks that the refusal stays primary and the same cleanup cause is retained. |
| SchemaDowngradeGuardTest.kt | migrateOrClose preserves a known migration SQL failure and closes its real connection | `database_factory::tests::migrate_or_close_preserves_a_known_migration_sql_failure_and_closes_its_real_connection` | A SQLite statement-length limit forces the actual version read to fail. Checks the primary SQLite error code, physical close and identity of the separately retained cleanup cause. The Kotlin delegate's injected primary Throwable identity has no Rust counterpart. |
| SchemaDowngradeGuardNativeTest.kt | createDriver refuses a NEWER-schema database in-image | `database_factory::tests::create_driver_refuses_a_newer_schema_database_in_image` | Creates a real factory file, stamps v999 and checks the exact refusal, original bytes and directory contents. |
| SchemaDowngradeGuardNativeTest.kt | createReadOnlyDriver over a NEWER-schema file serves it file-backed in-image | `database_factory::tests::create_read_only_driver_over_a_newer_schema_file_serves_it_file_backed_in_image` | Ported through the real factory on bundled SQLite. A file stamped v999 still reports v999 and SQLite rejects a write. The database bytes stay unchanged and no side files are created in the rollback-journal mode Plainbase uses for its app database. If an operator switches the database to WAL outside Plainbase, SQLite creates `-wal` and `-shm` on a read-only open and leaves them after close, in both the JVM and Rust servers. |
| SchemaDowngradeGuardNativeTest.kt | createReadOnlyDriver over a current-schema file serves a trivial SELECT in-image | `database_factory::tests::create_read_only_driver_over_a_current_schema_file_serves_a_trivial_select_in_image` | Ported through the real factory on bundled SQLite. SELECT 1 returns 1, SQLite reports the current file version and rejects a write, and the bytes and directory entries stay unchanged in the rollback-journal mode Plainbase uses for its app database. If an operator switches the current-schema file to WAL outside Plainbase, SQLite creates `-wal` and `-shm` on a read-only open and leaves them after close, in both the JVM and Rust servers. |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | malformed, future-version, and invalid-binding snapshots all fail closed and can never earn trust | `sql_delight_root_topology_repository::tests::malformed_future_version_and_invalid_binding_snapshots_all_fail_closed_and_can_never_earn_trust` | Ported with the same three snapshots, root, binding, reference and manifest; exercises the real adapter and BindingLatch. Resolves the adapter-deferred row in domain/root.md. |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | the ERROR level does not change what observeBinding RETURNS: Unreadable whether the level is off or on | `sql_delight_root_topology_repository::tests::the_error_level_does_not_change_what_observe_binding_returns_unreadable_whether_the_level_is_off_or_on` | Ported with the same three snapshots; scoped tracing subscribers explicitly select OFF and ERROR on one unchanged fixture. Same return, zero/one event, ERROR level and message-prefix assertions. Parser-specific diagnostic text is not frozen, as in Kotlin. |
| frameworks/sqldelight/SqlDelightRootTopologyRepositoryTest.kt | a manifest from the previous binding cannot promote the currently configured binding | not applicable | Already ported in plainbase-domain `root/binding_latch.rs::tests::a_manifest_from_the_previous_binding_cannot_promote_the_currently_configured_binding`, recorded in domain/root.md. Exercises an in-memory recording repository, not this adapter. |
| nativeTest/frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a binding change | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_binding_change` | Ported with the same root, bindings, two paths and ids. A bounded WARN consumer remains blocked while an independent zero-timeout writer succeeds. Full message, including the two-binding count, is pinned. |
| nativeTest/frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a corrupt at-risk snapshot | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_corrupt_at_risk_snapshot` | Ported with the same root, binding, version-999 and invalid-UUID snapshots. The ERROR consumer blocks during the version refusal while a second writer succeeds; both complete messages are pinned. The invalid-binding phase pins text only. |


## Proposal repository

The repository tests keep the Kotlin inputs and assertions. Kotlin uses the factory's private in-memory database.
Rust uses a disposable `schema/18.db` copy whose structure matches a fresh file, as the migration-structure test's v18 case verifies.
The concurrent test needs a file database and uses a barrier to exercise two concurrent connections through one repository.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/ProposalRepositoryTest.kt | a fresh insert lands the current primary root='docs' (the domain row stays root-blind until C4) | `sql_delight_proposal_repository::tests::a_fresh_insert_lands_the_current_primary_root_docs_the_domain_row_stays_root_blind_until_c4` | Ported, same primary-root count assertion. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | a stored proposal round-trips every column (proposed_content byte-identical) | `sql_delight_proposal_repository::tests::a_stored_proposal_round_trips_every_column_proposed_content_byte_identical` | Ported, same BOM/CRLF bytes, with assertions for all 20 columns. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | all() returns proposals newest-first, stable for same-millis inserts via the id DESC tie-break | `sql_delight_proposal_repository::tests::all_returns_proposals_newest_first_stable_for_same_millis_inserts_via_the_id_desc_tie_break` | Ported, same ids and timestamps. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | reject flips PENDING -> REJECTED once; a second reject of the now-terminal row returns false | `sql_delight_proposal_repository::tests::reject_flips_pending_rejected_once_a_second_reject_of_the_now_terminal_row_returns_false` | Ported, same attribution, comment, timestamp and second-call refusal. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | reconcileApplyingToPending returns an APPLYING row to PENDING and leaves terminal rows untouched | `sql_delight_proposal_repository::tests::reconcile_applying_to_pending_returns_an_applying_row_to_pending_and_leaves_terminal_rows_untouched` | Ported, same applying and rejected rows. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | claimApplying is a CAS: a PENDING row claims once, then a re-claim of the now-APPLYING row returns false | `sql_delight_proposal_repository::tests::claim_applying_is_a_cas_a_pending_row_claims_once_then_a_re_claim_of_the_now_applying_row_returns_false` | Ported, same claim and refusal. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markApplied flips APPLYING -> APPLIED once, stamping commit/reason/approver; a second markApplied is false | `sql_delight_proposal_repository::tests::mark_applied_flips_applying_applied_once_stamping_commit_reason_approver_a_second_mark_applied_is_false` | Ported, same deadbeef commit, deferred reason and decision fields. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markApplied with a NULL approver pair stamps APPLIED with approver columns NULL (the recovery shape) | `sql_delight_proposal_repository::tests::mark_applied_with_a_null_approver_pair_stamps_applied_with_approver_columns_null_the_recovery_shape` | Ported, same recovery nulls and reason. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markConflicted and markFailed flip APPLYING -> terminal once; a second call is false | `sql_delight_proposal_repository::tests::mark_conflicted_and_mark_failed_flip_applying_terminal_once_a_second_call_is_false` | Ported, same two rows, reasons and second-call refusals. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | failConflicted flips CONFLICTED -> FAILED once; false on a non-CONFLICTED row | `sql_delight_proposal_repository::tests::fail_conflicted_flips_conflicted_failed_once_false_on_a_non_conflicted_row` | Ported, same pending/conflicted/failed sequence. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | rebaseToPending flips CONFLICTED -> PENDING once, re-pinning base/diff + leaving proposed_content byte-identical | `sql_delight_proposal_repository::tests::rebase_to_pending_flips_conflicted_pending_once_re_pinning_base_diff_leaving_proposed_content_byte_identical` | Ported, same relocated path, base, diff and metadata clearing. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | markPendingFromApplying flips APPLYING -> PENDING once (per-row); false on a non-APPLYING row | `sql_delight_proposal_repository::tests::mark_pending_from_applying_flips_applying_pending_once_per_row_false_on_a_non_applying_row` | Ported, same refusal/claim/recovery sequence. |
| frameworks/sqldelight/ProposalRepositoryTest.kt | allApplying returns only APPLYING rows with full proposed_content + pageId | `sql_delight_proposal_repository::tests::all_applying_returns_only_applying_rows_with_full_proposed_content_page_id` | Ported, same applying and pending rows and byte/id assertions. |
| frameworks/sqldelight/ProposalStatusCasTest.kt | two concurrent claimApplying calls: exactly one wins, the row ends APPLYING | `sql_delight_proposal_repository::tests::two_concurrent_claim_applying_calls_exactly_one_wins_the_row_ends_applying` | Ported, same initial row; two threads share one repo/file DB instead of one private-memory driver. |
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | the proposals table exists in the migrated native DB | `database_factory::tests::the_proposals_table_exists_in_the_migrated_native_db` | Checks the empty typed proposal list and the table name on the same memory creation path Kotlin actually uses, plus a v7 file which must gain the table through migration. The schema-18 copy remains a repository control. |

Rust-only controls: all eight CAS transitions over all six source statuses plus missing ids, with complete unchanged-column
assertions; nullable create rows and negative fractional-millisecond flooring; reconcile metadata preservation and zero
count; strict enum/domain decoding; wrong-storage-class reads through find_by_id, all and all_applying; eleven xerial
JDBC coercion oracle cases. Corpora and the Java regeneration program live in tests/fixtures/proposals/ and tests assert
case counts. This job names no additional Rust-only behavior in its plan entry.

Known type limit: the domain uses time::OffsetDateTime without large-dates, which supports years -9999 through 9999.
Kotlin Instant.fromEpochMilliseconds accepts the entire i64 millisecond range. A stored timestamp outside the Rust
range returns StoreError instead of Kotlin's successful decode; the corrupt-row corpus pins that refusal. Exact parity
there needs a coordinator-owned domain timestamp decision, not a repository-local replacement type.

## Token and audit repositories

Kotlin names below replace an em dash with a colon. Tests retain the Kotlin inputs and assertions.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | insert then findById returns the row; an unknown id is null | `sql_delight_api_token_repository::tests::insert_then_find_by_id_returns_the_row_an_unknown_id_is_null` | Ported over in-memory AppDb with the authoritative SQL table definition and statements. |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive stamps last-used and reports a row was updated; revoke sets revoked_at | `sql_delight_api_token_repository::tests::touch_if_active_stamps_last_used_and_reports_a_row_was_updated_revoke_sets_revoked_at` | Ported with the same two epoch-millisecond instants. |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive is a no-op (false, no stamp) once the row is revoked: the TOCTOU-safe conditional | `sql_delight_api_token_repository::tests::touch_if_active_is_a_no_op_false_no_stamp_once_the_row_is_revoked_the_toctou_safe_conditional` | Ported; the conditional SQL update supplies the affected-row count. |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive is a no-op (false) once the row is expired at the stamp instant | `sql_delight_api_token_repository::tests::touch_if_active_is_a_no_op_false_once_the_row_is_expired_at_the_stamp_instant` | Ported with the same expiry and stamp. |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | touchIfActive on an unknown id reports false | `sql_delight_api_token_repository::tests::touch_if_active_on_an_unknown_id_reports_false` | Ported. |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | modeOf returns null once the row is expired at the query instant (the live active-predicate) | `sql_delight_api_token_repository::tests::mode_of_returns_null_once_the_row_is_expired_at_the_query_instant_the_live_active_predicate` | Ported. |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | all() returns the inserted rows' metadata, ordered by created_at | `sql_delight_api_token_repository::tests::all_returns_the_inserted_rows_metadata_ordered_by_created_at` | Ported with the same a/b ids and timestamps. |
| frameworks/sqldelight/SqlDelightApiTokenRepositoryTest.kt | the list metadata type exposes no secret_hash property (a future leak the return type forbids) | `plainbase_domain::repository::api_token_repository::tests::the_list_metadata_type_exposes_no_secret_hash_property_a_future_leak_the_return_type_forbids` | Already ported in the domain crate and recorded in its repository ledger. Checks derived Debug field names instead of Kotlin property reflection. No duplicate test here. |
| frameworks/sqldelight/SqlDelightAuditRepositoryTest.kt | record then recent returns the entry with no field loss (human + anonymous) | `sql_delight_audit_repository::tests::record_then_recent_returns_the_entry_with_no_field_loss_human_anonymous` | Ported; full row equality also asserts id and nullable fields. |
| frameworks/sqldelight/SqlDelightAuditRepositoryTest.kt | recent returns newest-first, capped at the limit | `sql_delight_audit_repository::tests::recent_returns_newest_first_capped_at_the_limit` | Ported with old/mid/new at 1000/2000/3000. |
| frameworks/sqldelight/SqlDelightAuditRepositoryTest.kt | rows sharing a ts are ordered deterministically by id DESC (no nondeterministic tie-break) | `sql_delight_audit_repository::tests::rows_sharing_a_ts_are_ordered_deterministically_by_id_desc_no_nondeterministic_tie_break` | Ported with aaa/ccc/bbb at 5000. |
| domain/service/ApiTokenServiceTest.kt | mint then authenticate resolves to Agent and stamps last-used to the clock | `policy_services::mint_then_authenticate_resolves_to_agent_and_stamps_last_used_to_the_clock_on_sqlite` | Ported over a real temporary-file app database with the SQL token repository and the production TokenHasher and ApiTokenMinter, as Kotlin uses. Same inputs and assertions, including the movable clock. |
| domain/service/ApiTokenServiceTest.kt | a wrong secret resolves to Anonymous | `policy_services::a_wrong_secret_resolves_to_anonymous_on_sqlite` | Ported over a real temporary-file app database with the SQL token repository and the production TokenHasher and ApiTokenMinter, as Kotlin uses. Same inputs and assertions. |
| domain/service/ApiTokenServiceTest.kt | an unknown but well-formed prefix resolves to Anonymous | `policy_services::an_unknown_but_well_formed_prefix_resolves_to_anonymous_on_sqlite` | Ported over a real temporary-file app database with the SQL token repository and the production TokenHasher and ApiTokenMinter, as Kotlin uses. Same bearer and assertion. |
| domain/service/ApiTokenServiceTest.kt | a revoked token resolves to Anonymous | `policy_services::a_revoked_token_resolves_to_anonymous_on_sqlite` | Ported over a real temporary-file app database with the SQL token repository and the production TokenHasher and ApiTokenMinter, as Kotlin uses. Same inputs and assertions. |
| domain/service/ApiTokenServiceTest.kt | an expired token resolves to Anonymous once the clock passes expires_at | `policy_services::an_expired_token_resolves_to_anonymous_once_the_clock_passes_expires_at_on_sqlite` | Ported over a real temporary-file app database with the SQL token repository and the production TokenHasher and ApiTokenMinter, as Kotlin uses. Same inputs and assertions, including the one-hour TTL and the movable clock. |
| domain/service/ApiTokenServiceTest.kt | authenticate routes success through the conditional update: a lost TOCTOU race yields Anonymous | `policy_services::authenticate_routes_success_through_the_conditional_update_a_lost_toctou_race_yields_anonymous_on_sqlite` | Ported over a real temporary-file app database with the SQL token repository and the production TokenHasher and ApiTokenMinter, as Kotlin uses. Same inputs and assertions, including the race-losing decorator over the real repository. |
| domain/service/SecretHygieneTest.kt | mint and authenticate never log the plaintext or the secret segment | `secret_hygiene::mint_and_authenticate_never_log_the_plaintext_or_the_secret_segment` (plainbase-store) | Ported over real SQLite with ApiTokenMinter and TokenHasher, the same ci-bot label, wrong secret and unknown id; boolean Agent/Anonymous assertions verify all three authentication results. Deliberate divergence: deterministic injected minter bytes, whole-secret extraction at the first boundary after `pb_`, and five independent literal format rows. Uses the shared capture (tests/support/log_capture.rs), which records the message and every field of every event and span, with Interest::sometimes() and an extra dispatch guard; the unchanged TRACE probe proves capture is enabled. Restoring the old extraction fails the secrecy assertion before the length and exact-value guards. |
| nativeTest/frameworks/cli/MintTokenCommandNativeTest.kt | admin mint-token prints a recoverable token whose plaintext is never persisted | deferred | Needs unported AdminCommand and configuration/provisioning, plus native CLI capture. |
| domain/service/PolicyServiceTest.kt | checkEdit returns a grant on allow and audits exactly one 'allowed' row; checkRead audits nothing | `policy_services::check_edit_returns_a_grant_on_allow_and_audits_exactly_one_allowed_row_check_read_audits_nothing_on_sqlite` | Ported over a real temporary-file app database with the SQL role, token and audit repositories. Same inputs and assertions as Kotlin. |
| domain/service/PolicyServiceTest.kt | a denied mutating check audits exactly one 'denied' row before throwing | `policy_services::a_denied_mutating_check_audits_exactly_one_denied_row_before_throwing_on_sqlite` | Ported over a real temporary-file app database with the SQL role, token and audit repositories. Same inputs and assertions as Kotlin. |
| domain/service/CheckApproveMatrixTest.kt | ADMIN gets an ApproveGrant and the audit row is action=APPROVE decision=allowed | `policy_services::admin_gets_an_approve_grant_and_the_audit_row_is_action_approve_decision_allowed_on_sqlite` | Ported over a real temporary-file app database with the SQL role, token and audit repositories. Same inputs and assertions as Kotlin. |
| domain/service/CheckApproveMatrixTest.kt | VIEWER, EDITOR, every agent mode, and Anonymous are DENIED: the deny row is written BEFORE the throw | `policy_services::viewer_editor_every_agent_mode_and_anonymous_are_denied_the_deny_row_is_written_before_the_throw_on_sqlite` | Ported over a real temporary-file app database with the SQL repositories and production TokenHasher and ApiTokenMinter. Agent ids and secrets come from the real minter rather than fixed Kotlin test minters. Same modes, resources, facts and assertions. |
| domain/service/DiscussionPolicyTest.kt | viewer ownership allows only matching mutations and records one decision | `policy_services::viewer_ownership_allows_only_matching_mutations_and_records_one_decision_on_sqlite` | Ported over a real temporary-file app database with the SQL role, token and audit repositories. Same inputs and assertions as Kotlin; the `[denied, allowed]` order is the SQL `id DESC` tie-break under one fixed clock. |
| domain/service/DiscussionPolicyTest.kt | human discussion matrix keeps edits author-owned and viewer status starter-owned | `policy_services::human_discussion_matrix_keeps_edits_author_owned_and_viewer_status_starter_owned_on_sqlite` | Ported over a real temporary-file app database with the SQL role, token and audit repositories. Same inputs and assertions as Kotlin, 20 rows. |
| domain/service/DiscussionPolicyTest.kt | off-mode anonymous bypasses ownership and purge with no relied fact | `policy_services::off_mode_anonymous_bypasses_ownership_and_purge_with_no_relied_fact_on_sqlite` | Ported over a real temporary-file app database with the SQL role, token and audit repositories. Same inputs and assertions as Kotlin. |
| domain/service/DiscussionPolicyTest.kt | off-mode agents still require live tokens and discussion mode capability | `policy_services::off_mode_agents_still_require_live_tokens_and_discussion_mode_capability_on_sqlite` | Ported over a real temporary-file app database with the SQL repositories and production TokenHasher and ApiTokenMinter. Agent ids and secrets come from the real minter rather than fixed Kotlin test minters. Same modes, resources, facts and assertions. |
| domain/service/DiscussionPolicyTest.kt | configured disable precedes mode role and ownership for every known-root write | `policy_services::configured_disable_precedes_mode_role_and_ownership_for_every_known_root_write_on_sqlite` | Ported over a real temporary-file app database with the SQL repositories and production TokenHasher and ApiTokenMinter. Agent ids and secrets come from the real minter rather than fixed Kotlin test minters. Same modes, resources, facts and assertions. |
| domain/service/DiscussionPolicyTest.kt | null-root missing facts preserve caller permissions without consulting topology | `policy_services::null_root_missing_facts_preserve_caller_permissions_without_consulting_topology_on_sqlite` | Ported over a real temporary-file app database with the SQL repositories and production TokenHasher and ApiTokenMinter. Agent ids and secrets come from the real minter rather than fixed Kotlin test minters. Same modes, resources, facts and assertions. |
| domain/service/PolicyServiceTest.kt | the full role x action matrix for a Human subject | `policy_matrix::the_full_role_x_action_matrix_for_a_human_subject` | Real SQLite repositories, same viewer/editor/admin grants and 12 checks. Reversing enforcement fails the viewer edit denial. |
| domain/service/PolicyServiceTest.kt | anonymous and an unknown identity (no subject_role row) deny everything | `policy_matrix::anonymous_and_an_unknown_identity_no_subject_role_row_deny_everything` | Real SQLite repositories, same Anonymous and ghost inputs and four denied checks. Reversing enforcement fails the Anonymous read denial. |
| domain/service/PolicyServiceTest.kt | an Agent's mode maps onto the role axis: READ_ONLY -> VIEWER, PROPOSE/COMMIT -> EDITOR | `policy_matrix::an_agents_mode_maps_onto_the_role_axis_read_only_viewer_propose_commit_editor` | Real SQLite repositories, same fixed token ids, pb_x plaintext, zero hash bytes and seven checks. Reversing enforcement fails the READ_ONLY edit denial. |
| domain/service/PolicyServiceTest.kt | non-escalation: a 'role: admin' claim has ZERO effect: privilege is only the subject_role row | `policy_matrix::non_escalation_a_role_admin_claim_has_zero_effect_privilege_is_only_the_subject_role_row` | Real SQLite repositories, same editor role, denied manage and allowed edit of role: admin. Reversing enforcement fails manage denial. The fixture preserves the exact Kotlin name using a Unicode escape for its punctuation. |
| domain/service/CheckApproveMatrixTest.kt | OFF mode (enforced=false) authorizes EVERY principal incl. Anonymous (the E1 short-circuit) | `policy_matrix::off_mode_enforced_false_authorizes_every_principal_incl_anonymous_the_e1_short_circuit` | Real SQLite repositories, same Anonymous and nobody approvals of proposal:p1:approve. Reversing enforcement denies Anonymous. |
| domain/service/DiscussionPolicyTest.kt | agent mode remains live and separate from the human DISCUSS role | `policy_matrix::agent_mode_remains_live_and_separate_from_the_human_discuss_role` | Real SQLite repositories, same fixed token ids, pb_x plaintext, zero hash bytes, primary root, facts and 12 checks including revoke. Omitting the revoke grants the forbidden read. |

`tests/fixtures/policy-matrix.json` preserves the six exact Kotlin test names and inputs; each test asserts the
six-case total and its check count (12, 4, 7, 2, 2 and 12). `tests/fixtures/secret-hygiene.json` pins one
mint/auth secrecy case under `cases` and five literal delimiter-shape rows under `format_cases`;
`extracts_whole_secret_segment_for_valid_token_shapes` checks the independent whole-secret expectations.
These format rows are not additional mint/auth scenarios. The SQLite schema comes from the production `.sq` sources, using the same
single-threaded in-memory database shape as these Kotlin tests. The auth concurrency ports below use a shared file.

Fixture-only uses excluded: IndexHarness, IndexBuilderCheckpointTest, DiscussionWriterTest,
NativeRestWiring, ProposalDtoNativeTest, BearerExtractionTest and TokenAntiEnumerationTest.
Policy/approval matrix cases without audit or store-output assertions test policy decisions, not this adapter.
Route, facade and MCP tests (for example AuthMatrixTest and WriteAuthzOrderAndAuditOnceTest, which read
`audit.recent(50)` to count decision rows) take these adapters from IndexHarness through RestHarness,
AuthRouteHarness, MultiRootRestHarness or McpDiscussionFixture. Their subject is the route or facade, and they move
with those unported harnesses.

Rust-only checks cover every mode and optional timestamp, negative fractional-millisecond flooring,
the exact expiry boundary, live revocation, label lookup after expiry/revocation, repeated/unknown revokes,
duplicate ids, invalid stored enum names, every token read projection with wrong SQLite storage classes,
audit wrong storage classes, zero/negative/extreme signed LIMIT values and duplicate audit ids.
Wrong-storage fixture rows are in `tests/fixtures/tokens-audit/coercions.sql`, with asserted row counts.

Recorded deviation (coordinator ruling 2026-11-13): the at-risk snapshot decoder (serde) refuses some hand-edited JSON
that kotlinx's default `Json` reads: duplicate keys (kotlinx keeps the last), integers written quoted, with leading
zeros or in exponent form, raw TAB or LF inside a string, and lone-surrogate escapes. Kotlin and Rust encode the
snapshot byte-identically, so only an external edit of the column reaches this, and the Rust result fails closed: the
row is Unreadable and the root can never earn trust. No input is accepted by Rust and refused by Kotlin.

Rust-only checks for SqlDelightRootTopologyRepository:

- `sql_delight_root_topology_repository::tests::missing_and_unknown_fields_and_invalid_values_remain_unsatisfiable_rows`
- `sql_delight_root_topology_repository::tests::first_sight_and_rebind_snapshot_all_live_bindings_and_revoke_without_changing_binding_epoch`
- `sql_delight_root_topology_repository::tests::fresh_observation_starts_at_one_and_only_exact_trusted_status_is_trusted`
- `sql_delight_root_topology_repository::tests::decoding_normalizes_paths_and_keeps_first_duplicate_order`
- `sql_delight_root_topology_repository::tests::xerial_storage_class_coercions_apply_before_every_column_adapter`
- `sql_delight_root_topology_repository::tests::observation_increment_wraps_like_kotlin_long`
- `sql_delight_root_topology_repository::tests::failed_revocation_rolls_back_the_binding_and_emits_no_rebind_warning`
- `sql_delight_root_topology_repository::tests::invalid_rows_in_other_roots_fail_before_snapshot_filtering`

## Retirement adapter

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | byte identity at one occurrence: every record renders exactly the text the in-transaction call wrote | `sql_delight_retirement_repository::tests::byte_identity_at_one_occurrence_every_record_renders_exactly_the_text_the_in_transaction_call_wrote` | Ported with identical roots, ids, stamps, advances, witnesses and six exact messages. Expected templates are frozen in retirement/log-templates.tsv. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | dedupe suffix: proofs sharing one key render ONE line carrying the occurrence count | `sql_delight_retirement_repository::tests::dedupe_suffix_proofs_sharing_one_key_render_one_line_carrying_the_occurrence_count` | Ported, same three proofs and exact occurrence suffix. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | refusal summing: several partial refutations of one root and source render one SUMMED line | `sql_delight_retirement_repository::tests::refusal_summing_several_partial_refutations_of_one_root_and_source_render_one_summed_line` | Ported, same three partially refuted two-cover proofs, summed delta and occurrence count. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | cap overflow: the budget is JOINT across notes and refusals, and the overflow is announced | `sql_delight_retirement_repository::tests::cap_overflow_the_budget_is_joint_across_notes_and_refusals_and_the_overflow_is_announced` | Ported, same 63 distinct note keys followed by two refusal keys; 64 records, overflow and summary. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | null-token staleness is dropped at ACCUMULATION, so it never spends a budget slot | `sql_delight_retirement_repository::tests::null_token_staleness_is_dropped_at_accumulation_so_it_never_spends_a_budget_slot` | Ported, same 64 rowless fillers and rowful positive control. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | a rolled-back transaction emits nothing, and the same batch that commits emits its records | `sql_delight_retirement_repository::tests::a_rolled_back_transaction_emits_nothing_and_the_same_batch_that_commits_emits_its_records` | Adapted: concrete Rust HashSet cannot throw from contains. A NULL observation on the second proof fails decoding after the first note accumulates; repair it and the identical batch emits the same three messages. The commit half passes an empty witness set where Kotlin passes a non-empty set that never matches; both leave each proof whole. A separate trigger failure proves all durable retirement changes roll back too. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | levels off at CONSTRUCTION accumulate nothing, even when the level is turned on inside the transaction | `sql_delight_retirement_repository::tests::levels_off_at_construction_accumulate_nothing_even_when_the_level_is_turned_on_inside_the_transaction` | Ported, same four-record control and measured batches; scoped tracing subscriber changes levels in the availability callback and verifies the flip. |
| frameworks/sqldelight/DeferredProofLogEmissionTest.kt | emission order: notes, then refusal totals, then the overflow notice, then the pass summary | `sql_delight_retirement_repository::tests::emission_order_notes_then_refusal_totals_then_the_overflow_notice_then_the_pass_summary` | Ported, same 65 proofs and ordered advance; compares the entire 66-message vector. |
| frameworks/sqldelight/RetirementCrossRootIsolationTest.kt | retiring (main, X) reaps only main's dirty_page + page_checkpoint rows; extra's same-id rows survive | `cross_adapter::retiring_main_x_reaps_only_mains_dirty_page_page_checkpoint_rows_extras_same_id_rows_survive` | Ported over one real file with the same id, paths, materialization, hashes, stages and checkpoint values. Both roots are seeded in a single replace; only the retired root loses recovery state. |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a stale proof | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_stale_proof` | Ported with the same root, stamps and proof. A bounded one-shot tracing subscriber blocks WARN; a second file connection takes zero-timeout BEGIN IMMEDIATE and rolls back its probe. Full message is frozen in tests/fixtures/cross_adapter/logs.tsv. |
| nativeTest frameworks/sqldelight/TransactionLogEmissionNativeTest.kt | a blocked log consumer does not hold the write lock through a revoke | `cross_adapter::a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_revoke` | Ported with the same root and observation. The INFO consumer is held blocked while a second connection takes zero-timeout BEGIN IMMEDIATE. Full message is frozen in tests/fixtures/cross_adapter/logs.tsv. |

Every EPOCH fixture earns its confirmation through the public ObservationEpoch API on a separate token store, keeping
Kotlin's root, source, stamps, cover order and values without widening the production proof mint.
Every captured emission also acquires BEGIN IMMEDIATE on a distinct AppDb with a zero busy timeout, proving the consumer
runs after the app-DB write lock is released.

Additional Rust checks cover in-transaction availability (one read), BEGIN-before-observation ordering, ordered retirement,
root isolation, original tombstone timestamps, one clock read, pre-epoch millisecond flooring, atomic recovery deletion,
rollback after a failing advance, advances-only calls, the eight-plus-one log sample, missing-row advance deduplication,
empty calls, stale binding stamps, unavailable evidence, observation defaults/wrapping, binding-epoch preservation
and cached statement reuse across the apply loop (`retirement_loop_reuses_read_and_write_statements`).

The 12-case JVM corpus retirement/columns.tsv was generated by the adjacent ColumnOracle.java with sqlite-jdbc 3.53.4.0.
It pins getBytes/getString/getLong/getBoolean on nonmatching storage classes, malformed UTF-8, numeric prefixes, REALs,
overflow, low-32-bit Boolean conversion and NULL. All repository read sites use ValueRef then the JDBC conversion before
the existing domain adapters. A TEXT id containing 16 bytes is retired as a valid id, a BLOB head becomes text, and a BLOB
root is decoded by observations. The plan's proposed strict REAL epoch rejection differs from the installed Kotlin JDBC
cursor, which truncates REALs through sqlite3_column_int64. This port follows Kotlin coercion, including for binding_epoch.
No DeferredProofLogEmissionTest row is deferred or not applicable. The cross-adapter rows above are ported in
`tests/cross_adapter.rs`. Broader absence-world scenarios retain their existing deferred entries in the domain ledger and
remain with their assigned integration units.

## Identity map repository

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | unchanged confirmation advances only the root binding epoch, once, with no per-page writes | `sql_delight_id_map_repository::tests::unchanged_confirmation_advances_only_the_root_binding_epoch_once_with_no_per_page_writes` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. SQLite write-audit triggers on `id_map` and `root_observation` replace the driver's executed-SQL list; they count changed rows, not statements. Kotlin's `transactionCount shouldBe 1` is not asserted: AppDb has no transaction counter, and the single `AppDb::write` is established by reading the code only. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | invalid confirmation input returns false without opening a transaction | `sql_delight_id_map_repository::tests::invalid_confirmation_input_returns_false_without_opening_a_transaction` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. The same-thread AppDb checkout guard proves rejection occurs before opening a transaction. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a missing root observation returns false without touching its live bindings | `sql_delight_id_map_repository::tests::a_missing_root_observation_returns_false_without_touching_its_live_bindings` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. Kotlin's `transactionCount shouldBe 1` (the epoch row is read inside the transaction) is not asserted: AppDb has no transaction counter. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | set mismatches, an extra row, and a matching tombstone fail closed without changing state | `sql_delight_id_map_repository::tests::set_mismatches_an_extra_row_and_a_matching_tombstone_fail_closed_without_changing_state` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. The tombstone row is written through the `retire` query with Kotlin's values instead of a raw INSERT; no row conflicts. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | real, negative, and exhausted epochs fail before every binding mismatch or matching tombstone | `sql_delight_id_map_repository::tests::real_negative_and_exhausted_epochs_fail_before_every_binding_mismatch_or_matching_tombstone` | Ported on copies of schema 18 through AppDb with Kotlin's epochs, scenarios and expected values. Write-audit triggers replace `executedSql shouldBe emptyList()`. The tombstone scenario stamps `retired_at` 99 where Kotlin stamps 100; no assertion reads the stamp. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | confirmation is root-scoped across live and retired claims in another root | `sql_delight_id_map_repository::tests::confirmation_is_root_scoped_across_live_and_retired_claims_in_another_root` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | malformed, negative, and overflowing binding epochs throw before any confirmation write | `sql_delight_id_map_repository::tests::malformed_negative_and_overflowing_binding_epochs_throw_before_any_confirmation_write` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a failure in the guarded epoch update rolls the confirmation transaction back | `sql_delight_id_map_repository::tests::a_failure_in_the_guarded_epoch_update_rolls_the_confirmation_transaction_back` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. An AFTER UPDATE RAISE(FAIL) trigger replaces the JDBC after-update injected exception; checks the same rollback, but not JVM exception identity. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a post-update confirmation failure leaves file-backed bindings and epoch unchanged after reopen | `sql_delight_id_map_repository::tests::a_post_update_confirmation_failure_leaves_file_backed_bindings_and_epoch_unchanged_after_reopen` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. An AFTER UPDATE RAISE(FAIL) trigger replaces the JDBC after-update injected exception; checks the same rollback after reopen, but not JVM exception identity. The in-session `bindings` and `binding_epoch` checks before reopen are not repeated; `a_failure_in_the_guarded_epoch_update_rolls_the_confirmation_transaction_back` makes them on the same file-backed scenario. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | bind/find round-trip, including the materialized flag and the live rooted path | `sql_delight_id_map_repository::tests::bind_find_round_trip_including_the_materialized_flag_and_the_live_rooted_path` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | the composite key is per root: the same relative path binds independently under two roots | `sql_delight_id_map_repository::tests::the_composite_key_is_per_root_the_same_relative_path_binds_independently_under_two_roots` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | roots() is empty on a fresh db and distinct over bindings | `sql_delight_id_map_repository::tests::roots_is_empty_on_a_fresh_db_and_distinct_over_bindings` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | markMaterialized flips only the flag | `sql_delight_id_map_repository::tests::mark_materialized_flips_only_the_flag` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | rebinding a key to a new id replaces the binding (duplicate reassignment) | `sql_delight_id_map_repository::tests::rebinding_a_key_to_a_new_id_replaces_the_binding_duplicate_reassignment` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | an id moving to a new path supersedes its stale row (a moved file keeps its id) | `sql_delight_id_map_repository::tests::an_id_moving_to_a_new_path_supersedes_its_stale_row_a_moved_file_keeps_its_id` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | ...but a bind that states NO authority takes the id from NOBODY: it is refused, and nothing is written | `sql_delight_id_map_repository::tests::but_a_bind_that_states_no_authority_takes_the_id_from_nobody_it_is_refused_and_nothing_is_written` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | per-root identity (C5): the same relative path under ANOTHER root leaves BOTH bindings live - no cross-root supersede | `sql_delight_id_map_repository::tests::per_root_identity_c5_the_same_relative_path_under_another_root_leaves_both_bindings_live_no_cross_root_supersede` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | the WITHIN-root move supersede is atomic: a failed upsert rolls the stale-unbind back, never orphaning the id | `sql_delight_id_map_repository::tests::the_within_root_move_supersede_is_atomic_a_failed_upsert_rolls_the_stale_unbind_back_never_orphaning_the_id` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. A BEFORE INSERT trigger replaces the JDBC upsert fault. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | every IdentityIssue variant survives the record/issues round-trip | `sql_delight_id_map_repository::tests::every_identity_issue_variant_survives_the_record_issues_round_trip` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a path_collision keeps the NFD loser's raw name verbatim : never normalized back into keptPath | `sql_delight_id_map_repository::tests::a_path_collision_keeps_the_nfd_losers_raw_name_verbatim_never_normalized_back_into_kept_path` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | recording the same issue twice keeps one row (re-running adopt never grows the list) | `sql_delight_id_map_repository::tests::recording_the_same_issue_twice_keeps_one_row_re_running_adopt_never_grows_the_list` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | the natural key distinguishes roots: the same paths under different roots are two issue rows | `sql_delight_id_map_repository::tests::the_natural_key_distinguishes_roots_the_same_paths_under_different_roots_are_two_issue_rows` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | re-recording an issue whose message changed refreshes it: one row, current guidance | `sql_delight_id_map_repository::tests::re_recording_an_issue_whose_message_changed_refreshes_it_one_row_current_guidance` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | dedup holds for variants with absent key columns (the SQLite NULL-distinct-in-UNIQUE trap) | `sql_delight_id_map_repository::tests::dedup_holds_for_variants_with_absent_key_columns_the_sqlite_null_distinct_in_unique_trap` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | other_root is the sentinel for EVERY surviving kind: none of them names a second root (direct SQL) | `sql_delight_id_map_repository::tests::other_root_is_the_sentinel_for_every_surviving_kind_none_of_them_names_a_second_root_direct_sql` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | binary at rest: every stored id_map.id is exactly 16 bytes (direct SQL, below the adapter) | `sql_delight_id_map_repository::tests::binary_at_rest_every_stored_id_map_id_is_exactly_16_bytes_direct_sql_below_the_adapter` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | retired-unbound whole and point reads agree across roots, reclaim, refusal, and defensive live state | `sql_delight_id_map_repository::tests::retired_unbound_whole_and_point_reads_agree_across_roots_reclaim_refusal_and_defensive_live_state` | Ported with the same inputs and expected values on copies of schema 18 through AppDb. `retiredBindings().single { ... }` is ported as `find`: the (root, id) primary key admits at most one match. The import-shaped live row is written through the `upsertBinding` query instead of a raw INSERT; no row conflicts. |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a real accepted proof retires the rooted binding, deletes recovery state, and leaves authority reads read-only | `cross_adapter::a_real_accepted_proof_retires_the_rooted_binding_deletes_recovery_state_and_leaves_authority_reads_read_only` | Ported with the same rooted bindings, ids, checkpoint paths and recovery hashes. The real accepted proof deletes only its binding and recovery state; metadata equality and one traced statement per authority read pin read-only behavior. |

Native rows that build the identity map with another adapter, ported in `tests/cross_adapter.rs`:

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| nativeTest frameworks/sqldelight/BindRevokesProofNativeTest.kt | unchanged confirmation revokes an epoch proof without changing observation or recovery state | `cross_adapter::unchanged_confirmation_revokes_an_epoch_proof_without_changing_observation_or_recovery_state` | Ported on a real file with the same path, id and recovery row. The epoch proof is earned through ObservationEpoch on independent tokens because the Rust inferred mint is private. Confirmation leaves observation unchanged, advances epoch to 1 and preserves both live binding and recovery. |
| nativeTest frameworks/sqldelight/BindRevokesProofNativeTest.kt | a re-bind revokes a proof minted before it - the re-created binding and its dirty_page recovery row survive | `cross_adapter::a_re_bind_revokes_a_proof_minted_before_it_the_re_created_binding_and_its_dirty_page_recovery_row_survive` | Ported with the same id, path and recovery row, earning the EPOCH proof through the public ObservationEpoch API. The observation is also asserted unchanged, isolating binding freshness. |
| nativeTest frameworks/sqldelight/SearchRetirementQueriesNativeTest.kt | whole and point reads agree across roots, reclaim, and tombstone cardinality in-image | `cross_adapter::whole_and_point_reads_agree_across_roots_reclaim_and_tombstone_cardinality_in_image` | Ported with the same five ids, rooted paths, survivor checkpoint and dirty row. SQLite trace pins one actual statement and no transaction for each authority read; captured SQL is prepared to verify zero/two parameters and query plans. Metadata is unchanged; same-path reclaim physically removes exactly one tombstone. |
| nativeTest frameworks/sqldelight/SearchRetirementQueriesNativeTest.kt | same-root live and retired imported state fails closed for whole and point reads | `cross_adapter::same_root_live_and_retired_imported_state_fails_closed_for_whole_and_point_reads` | Ported with the same id and original/imported paths. Raw imported state retains a tombstone alongside a live claim; whole and point reads both exclude it in one autocommit statement and leave both claims unchanged. |

Rust-only checks cover TEXT/TEXT/empty-BLOB sentinel storage classes, strict kind and malformed-field refusal, the 13-case regenerated xerial getter oracle, wrong-storage-class repository reads, refusal versus idempotent-bind epoch advancement, occupied-destination refusal ordering and tombstone precedence, the lost guarded-update failure, and cached statement reuse across repeated binds (`repeated_bind_reuses_read_and_write_statements`). No assigned Kotlin test is not applicable. The native identity-map cases are in the next section.

## Identity map native tests

No row builds another adapter: `rootObservationQueries` and `idMapQueries` are generated queries, run here through their
labeled SQL, and `PageRootResolver` is a domain service over the identity map port. Each test runs on a copy of schema 18
through AppDb with Kotlin's ids, paths and expected values.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | same binding preserves state while every bound bind advances the epoch in-image | `sql_delight_id_map_repository::tests::same_binding_preserves_state_while_every_bound_bind_advances_the_epoch_in_image` | Ported. The observation row is written and read through the `RootObservation` labels `upsertObservation` and `selectObservationAndEpoch`. The repository uses the fixture's fixed clock; no assertion reads `retired_at`. |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | rootsHoldingId, retiredRootsHoldingId and retiredAt round-trip in-image | `sql_delight_id_map_repository::tests::roots_holding_id_retired_roots_holding_id_and_retired_at_round_trip_in_image` | Ported. |
| nativeTest frameworks/sqldelight/IdMapClaimantQueriesNativeTest.kt | the claimant queries return BOTH rows for a dual-root id in-image | `sql_delight_id_map_repository::tests::the_claimant_queries_return_both_rows_for_a_dual_root_id_in_image` | Ported. The two tombstone rows are counted through the `IdMap` label `selectRetiredRowsById`, decoded by the repository's own row reader. |
| nativeTest frameworks/sqldelight/ClaimantStateAtomicityTest.kt | claimantState reads live and retired in ONE statement with no transaction in-image | `sql_delight_id_map_repository::tests::claimant_state_reads_live_and_retired_in_one_statement_with_no_transaction_in_image` | Ported. Kotlin's `CountingDriver` spy becomes a `trace_v2` statement recorder (rusqlite's dev-only `trace` feature) that the opener installs on every connection of the AppDb the repository reads through. As in Kotlin, the two binds run through the same repository, the recorder is cleared, and after `claimant_state` it must hold exactly one statement (`executeQueries == 1`). The no-transaction half (`transactions == 0`) is observed by behavior: a second AppDb on the same file holds `BEGIN IMMEDIATE` while `claimant_state` runs, and only a bare read succeeds under it (a `write` fails BUSY after the 3000 ms budget). Kotlin's `retired.count { it.id == x } == 1` is asserted. Seen red: an extra `selectRetiredRowsById` select before the combined select records two statements. |
| nativeTest frameworks/sqldelight/DualRootIdentitySurvivalTest.kt | a cross-root duplicate id survives displacement and reclaim in-image | `sql_delight_id_map_repository::tests::a_cross_root_duplicate_id_survives_displacement_and_reclaim_in_image` | Ported, including the fail-closed `PageRootResolver::resolve` step with every root's policy set to `ContentPathPolicy::all()`. Kotlin creates the two root directories; `RootBackend::Local` is a descriptor the resolver never reads, so none is created. Both documented back-outs were run: a global unretire turns the extra-root tombstone survival assertion red, and a global unbind-stale turns the dual-holder assertion red. |
| nativeTest frameworks/sqldelight/PerRootTombstoneTest.kt | two roots each hold their own tombstone for one id in-image | `sql_delight_id_map_repository::tests::two_roots_each_hold_their_own_tombstone_for_one_id_in_image` | Ported. |
| nativeTest frameworks/sqldelight/RetiredReclaimNativeTest.kt | same-path bind reclaims a retired id and removes its tombstone in-image | `sql_delight_id_map_repository::tests::same_path_bind_reclaims_a_retired_id_and_removes_its_tombstone_in_image` | Ported. |
| nativeTest frameworks/sqldelight/IdMapIndexUsageTest.kt | retired_binding and id_map WHERE id (+ root) are index-served in-image | `sql_delight_id_map_repository::tests::retired_binding_and_id_map_where_id_root_are_index_served_in_image` | Runs the same four statements and substring checks on a factory-created file and on a copy of the committed schema 18 file. The fresh file exercises index creation from the current `.sq` DDL. |

## Joinable repositories

The following 17 tests use the same Kotlin inputs and assertions. Their in-memory schema comes from the authoritative
`.sq` definitions and every connection is opened through `AppDb`. Test names replace Kotlin camel case with snake case;
an em dash in a Kotlin name is recorded as a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/UserRepositoryTest.kt | inserting a duplicate username throws DuplicateUsernameException (the driver constraint is translated) | `sql_delight_user_repository::tests::inserting_a_duplicate_username_throws_duplicate_username_exception_the_driver_constraint_is_translated` | Ported; asserts the typed duplicate and intact first row. |
| frameworks/sqldelight/UserRepositoryTest.kt | inserting a distinct username succeeds | `sql_delight_user_repository::tests::inserting_a_distinct_username_succeeds` | Ported. |
| frameworks/sqldelight/SqlDelightRoleRepositoryTest.kt | upsert then roleOf returns the role; an unknown identity is null | `sql_delight_role_repository::tests::upsert_then_role_of_returns_the_role_an_unknown_identity_is_null` | Ported, including issuer isolation. |
| frameworks/sqldelight/SqlDelightRoleRepositoryTest.kt | upsert is insert-or-replace: a re-grant updates the role for the same identity | `sql_delight_role_repository::tests::upsert_is_insert_or_replace_a_re_grant_updates_the_role_for_the_same_identity` | Ported. |
| frameworks/sqldelight/SqlDelightRoleRepositoryTest.kt | all returns every subject role row with no loss | `sql_delight_role_repository::tests::all_returns_every_subject_role_row_with_no_loss` | Ported. |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | markUsed returns true exactly once: single-use | `sql_delight_setup_token_repository::tests::mark_used_returns_true_exactly_once_single_use` | Ported. |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | markUsed returns false for an expired token | `sql_delight_setup_token_repository::tests::mark_used_returns_false_for_an_expired_token` | Ported. |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | findByTokenHash round-trips purpose + user_id | `sql_delight_setup_token_repository::tests::find_by_token_hash_round_trips_purpose_user_id` | Ported. |
| frameworks/sqldelight/SetupTokenRepositoryTest.kt | prune deletes DEAD rows (used + expired) and keeps a live one | `sql_delight_setup_token_repository::tests::prune_deletes_dead_rows_used_expired_and_keeps_a_live_one` | Ported. |
| frameworks/sqldelight/SessionRepositoryTest.kt | insert then findByTokenHash returns the row; an unknown hash is null | `sql_delight_session_repository::tests::insert_then_find_by_token_hash_returns_the_row_an_unknown_hash_is_null` | Ported. |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive grants an active session and slides idle_expires_at | `sql_delight_session_repository::tests::touch_if_active_grants_an_active_session_and_slides_idle_expires_at` | Ported. |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive is a no-op (false) once the session is revoked | `sql_delight_session_repository::tests::touch_if_active_is_a_no_op_false_once_the_session_is_revoked` | Ported. |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive is a no-op (false) once idle-expired | `sql_delight_session_repository::tests::touch_if_active_is_a_no_op_false_once_idle_expired` | Ported. |
| frameworks/sqldelight/SessionRepositoryTest.kt | touchIfActive is a no-op (false) once absolute-expired, even within the idle window | `sql_delight_session_repository::tests::touch_if_active_is_a_no_op_false_once_absolute_expired_even_within_the_idle_window` | Ported, including 40 daily touches. |
| frameworks/sqldelight/SessionRepositoryTest.kt | revokeAllForUser revokes every active session for the user and none for others | `sql_delight_session_repository::tests::revoke_all_for_user_revokes_every_active_session_for_the_user_and_none_for_others` | Ported. |
| frameworks/sqldelight/SessionRepositoryTest.kt | prune deletes DEAD rows (revoked + absolute-expired + idle-expired) and keeps a live one | `sql_delight_session_repository::tests::prune_deletes_dead_rows_revoked_absolute_expired_idle_expired_and_keeps_a_live_one` | Ported. |
| frameworks/sqldelight/SessionRepositoryTest.kt | prune deletes an idle-expired-but-not-absolute row (provably dead) and keeps a still-idle-valid one | `sql_delight_session_repository::tests::prune_deletes_an_idle_expired_but_not_absolute_row_provably_dead_and_keeps_a_still_idle_valid_one` | Ported. |

The table below holds integration tests that also assert these adapters' output. Domain tests already exercise their
services over fakes, as recorded in `ledger/domain/service.md`; those are not execution evidence for the SQL adapters.
The four transaction-body rows below are ported as real-SQLite twins in `tests/d2_rollback.rs` (test names suffixed
`_on_sqlite`), through the `plainbase-security` dev-dependency: the real `Argon2PasswordHasher`, token minters and
`TokenHasher`. The remaining setup, password-change and session tests run in `tests/auth_services.rs` over the same
file-backed database shape and real security adapters, including the conditional-update/revoke race.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/service/SetupServiceTest.kt | bootstrap creates a user + a builtin ADMIN grant and marks the token used | `auth_services::bootstrap_creates_a_user_a_builtin_admin_grant_and_marks_the_token_used_on_sqlite` | Ported with the same inputs and assertions over a fresh app database file, real SQL repositories, Argon2 at 256 KiB and 1 iteration, and real minters and TokenHasher. As in Kotlin, the assertions read the user, ADMIN grant and admin count, not used_at. |
| domain/service/SetupServiceTest.kt | a second consume of the same token fails: single-use | `auth_services::a_second_consume_of_the_same_token_fails_single_use_on_sqlite` | Ported on the same real-SQLite fixture: alice succeeds, bob is refused on the same token. |
| domain/service/SetupServiceTest.kt | a bootstrap consume with an already-taken username → UsernameExists (409), NOT a 500, and the token is not burned | `d2_rollback::a_bootstrap_consume_with_an_already_taken_username_username_exists_409_not_a_500_and_the_token_is_not_burned_on_sqlite` | Ported on a temporary app database file (the four auth tables from their `.sq` DDL, 3000 ms busy timeout) with the real Argon2 at 256 KiB and 1 iteration, the real minters and the SQL repositories. Also asserts the commit decisions `[true, false, true]`, read from SQLite's statement trace. |
| domain/service/SetupServiceTest.kt | consumeBootstrap REJECTS a RESET token: no cross-purpose privilege escalation to a new ADMIN | `auth_services::consume_bootstrap_rejects_a_reset_token_no_cross_purpose_privilege_escalation_to_a_new_admin_on_sqlite` | Ported with alice, an admin-issued reset and attacker: TokenInvalid, no attacker row, one enabled admin. |
| domain/service/SetupServiceTest.kt | consumeReset REJECTS a BOOTSTRAP token: purpose-bound symmetry can't regress | `auth_services::consume_reset_rejects_a_bootstrap_token_purpose_bound_symmetry_cant_regress_on_sqlite` | Ported with the same bootstrap token and pw; reset returns TokenInvalid. |
| domain/service/SetupServiceTest.kt | the argon2 hash is NOT run for a bogus/cross-purpose token, but IS for a valid one (fix E) | `auth_services::the_argon2_hash_is_not_run_for_a_bogus_cross_purpose_token_but_is_for_a_valid_one_fix_e_on_sqlite` | Ported with a counting decorator over real Argon2: pb_bogus_token hashes zero times, valid bootstrap once, cross-purpose reset adds no hash. |
| domain/service/SetupServiceTest.kt | a concurrent double-consume of one token admits exactly one (atomic markUsed + txn) | `auth_services::a_concurrent_double_consume_of_one_token_admits_exactly_one_atomic_mark_used_txn_on_sqlite` | Ported with alice and bob in two real threads over pooled connections to one file; exactly one Created and one enabled admin. Worker errors propagate to the test. |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword revokes ALL of the user's sessions; a wrong current password leaves them intact | `auth_services::change_password_revokes_all_of_the_users_sessions_a_wrong_current_password_leaves_them_intact_on_sqlite` | Ported with two live sessions and the same wrong, old-pw and new-pw proofs: wrong proof preserves authentication, correct proof revokes both. |
| domain/service/RevokeAllOnPasswordChangeTest.kt | consumeReset revokes ALL of the user's sessions | `auth_services::consume_reset_revokes_all_of_the_users_sessions_on_sqlite` | Ported: a session created after reset issuance authenticates before consumption and fails afterward. |
| domain/service/RevokeAllOnPasswordChangeTest.kt | changePassword rolls BOTH writes back when revoke fails: the old hash + the old sessions survive (B2b) | `d2_rollback::change_password_rolls_both_writes_back_when_revoke_fails_the_old_hash_the_old_sessions_survive_b2b_on_sqlite` | Ported on the same fixture. Kotlin's throwing `SessionRepository` (`:102`) joins through the thread-local connection; here the joined revoke reaches only the scope, so a runner decorator over the database hands the body a scope whose `sessions().revoke_all_for_user` fails. `shouldThrow<RuntimeException>` is the `Err` with the injected message. Also asserts the commit decisions `[true, false]`. |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a user deleted between the verify and the txn body → UserNotFound, no rows mutated (B2b) | `auth_services::a_user_deleted_between_the_verify_and_the_txn_body_user_not_found_no_rows_mutated_b2b_on_sqlite` | Ported with one call counter spanning the held SQL repository and a decorated transaction scope: first read returns the real row, second returns None. UserNotFound, live session survives, new-pw never took effect. No physical delete, matching Kotlin's decorator. |
| domain/service/RevokeAllOnPasswordChangeTest.kt | a concurrent password change committed before the txn body → WrongCurrentPassword, the newer hash survives (B2b drift) | `auth_services::a_concurrent_password_change_committed_before_the_txn_body_wrong_current_password_the_newer_hash_survives_b2b_drift_on_sqlite` | Ported: the held repository returns the original row after committing a real winner-pw reset. The transaction's real re-read sees drift; stale old-pw loses, winner-pw survives, loser-pw never takes effect. |
| domain/service/LoginRaceDisableTest.kt | a disable+revoke committed during the verify window leaves NO valid session for the user | `d2_rollback::a_disable_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite` | Ported on the same fixture with `std::thread::scope` and two `Barrier`s in place of the `CountDownLatch`es around the real Argon2 verify; only the first `verify` parks, as the spent latches let later calls through. The adversary is `in_transaction` over the same database with `set_disabled` and `revoke_all_for_user_in` through the scope. |
| domain/service/LoginRaceDisableTest.kt | a password change+revoke committed during the verify window leaves NO valid session for the user | `d2_rollback::a_password_change_revoke_committed_during_the_verify_window_leaves_no_valid_session_for_the_user_on_sqlite` | Ported as the row above; the adversary is `change_password` over a separate fixture with its own non-parking hasher. |
| domain/service/SessionServiceTest.kt | mint then authenticate resolves to Human(builtin, userId) | `auth_services::mint_then_authenticate_resolves_to_human_builtin_user_id_on_sqlite` | Ported with real security adapters, t0 epoch millis 1700000000000, 7/30-day TTLs and a one-hour step: Human(builtin, u1), same CSRF bytes. |
| domain/service/SessionServiceTest.kt | a revoked session authenticates to null | `auth_services::a_revoked_session_authenticates_to_null_on_sqlite` | Ported with the same deterministic clock and real SQLite revoke and conditional touch. |
| domain/service/SessionServiceTest.kt | an idle-expired session authenticates to null | `auth_services::an_idle_expired_session_authenticates_to_null_on_sqlite` | Ported with clock at t0 plus 8 days and the same 7-day idle TTL. |
| domain/service/SessionServiceTest.kt | an absolute-expired session authenticates to null even when kept active | `auth_services::an_absolute_expired_session_authenticates_to_null_even_when_kept_active_on_sqlite` | Ported with 40 daily authenticates, then t0 plus 31 days; the real SQL never extends the absolute cap. |
| domain/service/SessionServiceTest.kt | the DB stores the SHA-256 hash, never the plaintext cookie | `auth_services::the_db_stores_the_sha_256_hash_never_the_plaintext_cookie_on_sqlite` | Ported: the minted hash finds a real row and the plaintext's UTF-8 bytes do not. |
| domain/service/ConcurrentRevokeSessionTest.kt | authenticate routes success through the conditional UPDATE: a lost race yields null | `auth_services::authenticate_routes_success_through_the_conditional_update_a_lost_race_yields_null_on_sqlite` | Ported with RaceLosingRepo decorating the real SQL repository: an active stale row cannot override touch_if_active returning false. |
| domain/service/ConcurrentRevokeSessionTest.kt | a real revoke/authenticate race never grants after the revoke commits | `auth_services::a_real_revoke_authenticate_race_never_grants_after_the_revoke_commits_on_sqlite` | Ported with two real threads, 200 authenticates and real SQLite pooled connections. The sequentially consistent flag is read before authentication to avoid attributing a pre-revoke grant to after the commit; final authentication must fail. |
| frameworks/ktor/DisableUserAtomicTest.kt | success: disable sets the flag AND every pre-existing session fails authenticate (no valid session survives) | plainbase-guard `guarded_admin_facade::tests::success_disable_sets_the_flag_and_every_pre_existing_session_fails_authenticate_no_valid_session_survives` | GuardedAdminFacade and the security fixture are outside this crate; ported in plainbase-guard over this crate's `AppDb` on a temp file and its real repositories (`ledger/guard/ktor.md`). |
| frameworks/ktor/DisableUserAtomicTest.kt | rollback: a failure after setDisabled leaves the user STILL ENABLED and sessions STILL VALID (all-or-nothing) | plainbase-guard `guarded_admin_facade::tests::rollback_a_failure_after_set_disabled_leaves_the_user_still_enabled_and_sessions_still_valid_all_or_nothing` | Same: ported in plainbase-guard over this crate's `AppDb` and repositories, the revoke failing through a decorated unit of work (`ledger/guard/ktor.md`). Raw decorated-scope rollback also runs here. |
| frameworks/ktor/DisableUserAtomicTest.kt | a non-existent userId returns false without opening a transaction | plainbase-guard `guarded_admin_facade::tests::a_non_existent_user_id_returns_false_without_opening_a_transaction` | GuardedAdminFacade is outside this crate; ported in plainbase-guard over its test fakes, since the pre-check answers before the store is involved (`ledger/guard/ktor.md`). |
| frameworks/cli/GrantRoleCommandTest.kt | grant-role upserts a builtin role | deferred | Requires the unported AdminCommand, including its configured database-opening path. |
| frameworks/cli/GrantRoleCommandTest.kt | grant-role upserts a proxy-keyed role (the proxy first-admin seam) | deferred | Same CLI/database-opening harness blocker. |
| frameworks/cli/GrantRoleCommandTest.kt | an unknown role arg → exit 2, no row written | deferred | Same CLI/database-opening harness blocker. |
| frameworks/cli/GrantRoleCommandTest.kt | re-grant overwrites the role (idempotent upsert) | deferred | Same CLI/database-opening harness blocker. |
| frameworks/cli/GrantRoleCommandTest.kt | missing args → exit 2 | not applicable | Only asserts CLI argument parsing; no repository result is observed. |

Other references in policy, discussion, indexing and HTTP tests seed repositories for a different subject. They do not
assert these adapters' output. There is no assigned native test for these five Kotlin files.

Rust-only controls cover true commit, false rollback across all four repositories, decorated-scope failure rollback,
bare checkout and nested-run refusal, panic rollback and guard release, duplicate rollback of token consumption,
non-username constraint preservation, metadata/label/admin-count behavior, re-grant timestamp retention and SQL ordering,
expiry equality, persisted usage/revocation metadata, duplicate preservation, bulk versus individual revocation,
submillisecond idle-expiry carry and negative epoch-millisecond flooring. Each repository read surface has a wrong-storage
class control; the shared conversions also match all 11 frozen cases from the pinned xerial JDBC oracle in
`tests/fixtures/joinable/`. The oracle source beside the corpus documents regeneration.

The required mutation made the bound user insert check out a fresh connection through a new AppDb for the same file.
`true_commits_all_four_bound_repositories_on_the_same_connection` failed with `database is locked`; editing back to the
borrowed connection restored green. No mutation remains.

The `tests/d2_rollback.rs` mutation made `AppDb::write` end every transaction with `END TRANSACTION`, so a body that
returned `Err` committed. Two twins failed: the username-clash twin (the duplicate body's `mark_used` committed, so the
retry as `bob` got `TokenInvalid`) and the revoke-failure twin (the new hash committed, so `new-pw` changed the password
instead of being refused). Both login-race twins stayed green: no body in them returns `Err`, so the mutation cannot reach
them; they pin the in-transaction re-read. Thirteen unit tests in this crate failed too. Editing back restored green.
Replacing the login's in-transaction re-read (`plainbase-domain` `service/login_service.rs:79`) with the row read before
the verify turned both login-race twins red (`matches!(outcome, LoginOutcome::Disabled)` and
`matches!(outcome, LoginOutcome::InvalidCredentials)` failed), so the adversary commits inside the verify window; editing
back restored green.

Known representation limit: Rust's existing `OffsetDateTime` domain type has a narrower range than Kotlin Instant.
Stored timestamps outside that range, or a session idle-expiry addition outside it, return StoreError instead of
representing Kotlin's wider instant. Ordinary epoch-millisecond values and submillisecond boundary behavior are tested.

## Dirty-page, URL alias and page checkpoint repositories

Same inputs and assertions as Kotlin, which uses the factory's private in-memory database. Rust uses an AppDb on a disposable
`schema/18.db` copy whose structure matches a fresh file, as the migration-structure test's v18 case verifies.
`shouldContainExactlyInAnyOrder` is ported as a length check plus set equality. These rows resolve the adapter-deferred rows in
`ledger/domain/repository.md` (the DirtyPage, UrlAlias and PageCheckpoint adapter tests, and the adapter half named in the R18 row) and
`ledger/domain/model.md` (the canonical-shadow row); both files now point here.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | mark/all/get round-trip the root | `sql_delight_dirty_page_repository::tests::mark_all_get_round_trip_the_root` | Ported. |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | get/clear are root-scoped: the same id under another root is a different journal key | `sql_delight_dirty_page_repository::tests::get_clear_are_root_scoped_the_same_id_under_another_root_is_a_different_journal_key` | Ported. |
| frameworks/sqldelight/SqlDelightDirtyPageRepositoryTest.kt | isDirty is root-scoped: the same relative path under another root does not match | `sql_delight_dirty_page_repository::tests::is_dirty_is_root_scoped_the_same_relative_path_under_another_root_does_not_match` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | register/find round-trip and aliases() | `sql_delight_url_alias_repository::tests::register_find_round_trip_and_aliases` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | a cross-root target round-trips its OWN root, not the alias path's root (C2) | `sql_delight_url_alias_repository::tests::a_cross_root_target_round_trips_its_own_root_not_the_alias_paths_root_c2` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | chain-collapse on write: after two moves both old paths point at the page id, one hop each | `sql_delight_url_alias_repository::tests::chain_collapse_on_write_after_two_moves_both_old_paths_point_at_the_page_id_one_hop_each` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | re-registering a path re-points it (one row per rooted path) | `sql_delight_url_alias_repository::tests::re_registering_a_path_re_points_it_one_row_per_rooted_path` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | re-pointing an alias to a target in a DIFFERENT root carries the new target_root (FIX BLOCKING 1) | `sql_delight_url_alias_repository::tests::re_pointing_an_alias_to_a_target_in_a_different_root_carries_the_new_target_root_fix_blocking_1` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | the same alias path in two roots is two independent rows (per-root URL space, C2) | `sql_delight_url_alias_repository::tests::the_same_alias_path_in_two_roots_is_two_independent_rows_per_root_url_space_c2` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | canonical-shadow drop: the shadowed alias is removed and recorded as a redirect_conflict issue | `sql_delight_url_alias_repository::tests::canonical_shadow_drop_the_shadowed_alias_is_removed_and_recorded_as_a_redirect_conflict_issue` | Ported with the real `SqlDelightIdMapRepository` on the same AppDb. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | dropShadowed only drops its own root's row (a cross-root canonical never sheds another root's alias) | `sql_delight_url_alias_repository::tests::drop_shadowed_only_drops_its_own_roots_row_a_cross_root_canonical_never_sheds_another_roots_alias` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | dropShadowed is null when no alias claims the canonical path | `sql_delight_url_alias_repository::tests::drop_shadowed_is_null_when_no_alias_claims_the_canonical_path` | Ported. |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | binary at rest: every stored url_alias.id is exactly 16 bytes (direct SQL, below the adapter) | `sql_delight_url_alias_repository::tests::binary_at_rest_every_stored_url_alias_id_is_exactly_16_bytes_direct_sql_below_the_adapter` | Ported; direct SQL through `AppDb::read`. |
| frameworks/sqldelight/SqlDelightPageCheckpointRepositoryTest.kt | R18: replaceFrom retains a DOWN root's (root, id) checkpoint when a LIVE root holds the SAME id | `sql_delight_page_checkpoint_repository::tests::r18_replace_from_retains_a_down_roots_root_id_checkpoint_when_a_live_root_holds_the_same_id` | Ported against the real adapter, through `replace_from` on `dyn PageCheckpointRepository`. Pins the `(root, id)` key the in-memory domain port could not. |
| frameworks/sqldelight/SqlDelightPageCheckpointRepositoryTest.kt | replace/load round-trip the rooted key, including a null urlPath (collision loser) | `sql_delight_page_checkpoint_repository::tests::replace_load_round_trip_the_rooted_key_including_a_null_url_path_collision_loser` | Ported. |
| frameworks/sqldelight/SqlDelightPageCheckpointRepositoryTest.kt | a corrupt root name degrades load() to the empty checkpoint (§B3 advisory, never a startup failure) | `sql_delight_page_checkpoint_repository::tests::a_corrupt_root_name_degrades_load_to_the_empty_checkpoint_b3_advisory_never_a_startup_failure` | Ported with the same UPDATE. |
| nativeTest frameworks/runtime/ContentRepositoriesNativeTest.kt | content repositories are stable and usable over the supplied driver | deferred | Its subject is `ContentRepositories`, the runtime composition group (not ported), and the driver's statement counts. Its one adapter assertion, `SqlDelightDirtyPageRepository.get` after `mark` (:51-56), is the round trip `sql_delight_dirty_page_repository::tests::mark_all_get_round_trip_the_root` pins. |

No test the job entry assigns is deferred or not applicable; the ContentRepositories row above records a fixture use for
its one adapter assertion. Other files that reference these adapters build them as fixtures for
another subject (IndexBuilder, WritePipeline, retirement, search, object store, CLI recovery and the REST harnesses) or
belong to other units: RetirementCrossRootIsolationTest, SearchRetirementQueriesNativeTest and the SqlDelightIdMapRepositoryTest
proof-retire row are ported in the cross-adapter tests (`tests/cross_adapter.rs`). The migration rows of AppDbMigrationTest and AppDbMigrationNativeTest
are covered by the database factory tests above. `migrated_index_boot` covers the healthy startup row through the first rebuild.

Rust-only checks:

- `sql_delight_dirty_page_repository::tests::a_re_mark_replaces_path_hash_and_stage_of_the_same_rooted_page`
- `sql_delight_dirty_page_repository::tests::an_unknown_stored_stage_is_a_store_error_with_kotlins_value_of_message`
- `sql_delight_dirty_page_repository::tests::wrong_storage_classes_coerce_as_xerial_does_before_every_column_adapter`
- `sql_delight_url_alias_repository::tests::wrong_storage_classes_coerce_as_xerial_does_before_every_column_adapter`
- `sql_delight_page_checkpoint_repository::tests::one_undecodable_column_beside_a_valid_row_empties_the_whole_load`
  (corrupt url_path, IndexBuilderCheckpointTest's 3-byte id BLOB, corrupt root; each beside a valid row, so skipping
  only the bad row fails)
- `sql_delight_page_checkpoint_repository::tests::a_sql_failure_degrades_load_to_the_empty_checkpoint`
- `sql_delight_page_checkpoint_repository::tests::an_unreadable_checkpoint_logs_one_warning_with_kotlins_message_and_its_cause`
- `sql_delight_page_checkpoint_repository::tests::wrong_storage_classes_coerce_as_xerial_does_and_a_repeated_key_keeps_its_first_position_with_the_last_value`
- `sql_delight_page_checkpoint_repository::tests::a_failed_insert_rolls_replace_back_to_the_previous_complete_checkpoint`
- `sql_delight_dirty_page_repository::tests::all_decodes_every_row_before_any_stage_so_a_later_corrupt_root_outranks_an_earlier_bogus_stage`
  (Rust-only: Kotlin error precedence when two fields are corrupt; executeAsList decodes every row before Stage.valueOf)
- `sql_delight_url_alias_repository::tests::aliases_decodes_the_id_before_the_target_root_so_a_bad_id_outranks_a_bad_target_root`
  (Rust-only: Kotlin error precedence when two fields are corrupt; the SELECT * mapper decodes id before target_root)

Wrong-storage and corrupt rows live in `tests/fixtures/pages/`; tests assert their row counts. The read sites use the
shared `text`, `required_text` and `bytes` readers, which the 11-case xerial oracle in `tests/fixtures/joinable/` pins.

The required mutation let a corrupt url_path escape the checkpoint's containment: once as `.expect` (load panics) and
once as `.ok()` (the corrupt path read as a collision loser's `None`). Both times
`one_undecodable_column_beside_a_valid_row_empties_the_whole_load` failed on the `'a//b'` case; editing back restored
green. No mutation remains.

Not reproduced exactly: a `load` from inside a write on the same thread gets the pool's same-thread `Err`, so the empty
checkpoint, where Kotlin would join the open transaction and read it. No production caller loads inside a transaction
(IndexBuilder.kt:169 and `replace_from` call it bare).

## App database lifetime

The driver lifetime change has no assigned Kotlin test or assertion gap. Existing driver and factory rows above
retain their dispositions. Rust-only coverage in `begin_immediate_sqlite_driver::tests` includes:

- `memory_leases_keep_the_initialized_schema_and_bytes` reads a connection-local TEMP table and its BLOB across leases,
  with a 3000 ms busy timeout and foreign keys off. Opening fresh memory on every lease failed with
  `no such table: initial_state`. The mutation was removed.
- `memory_leases_wait_for_the_current_borrower_to_return` checks exclusive access across threads.
- `close_bars_new_and_waiting_memory_leases_before_the_lease_returns` and
  `close_also_joins_a_file_lease_whose_opener_has_not_finished` check that close bars new leases and drains outstanding leases.
- `same_thread_memory_reentry_and_close_inside_either_kind_of_lease_fail_promptly` checks self-wait prevention
  while retaining nested file-backed autocommit.
- `close_attempts_all_handles_and_keeps_failures_in_close_order`,
  `initialization_keeps_the_typed_failure_and_suppresses_the_close_failure`, and
  `initialization_unwind_closes_the_database_before_resuming` exercise real SQLite handles. The close failures
  are injected after SQLite closes the handles so the error paths leave no leaked handles.

The factory can preserve the typed initialization error through the caller's catch boundary, with any secondary
close error attached as a suppressed failure. At shutdown, `ServerResourceOwner.closeEntries` records resource
close failures. Ordinary statement failures remain `StoreError` at the port and reach the REST and MCP catch-alls.
The CLI and serve boot paths handle them as described below.

- `AdminCommand.run` logs unexpected database exceptions, prints `admin: unexpected failure`, and returns 1.
- `ReindexCommand.run` logs unexpected database exceptions and returns 1.
- `AdoptCommand` catches failures inside object hydrate, including app database reads by `dirtyPaths()`, logs `adopt hydrate failed`, prints `adopt: <message>`, and returns 1. It rethrows an `Error`. All other database exceptions escape `main`.
- During serve boot, failures inside object hydrate or bundle restore are caught, including app database reads by `dirtyPaths()` during hydrate. The handler rethrows an `Error`. For other caught failures, it logs `serve object hydrate or bundle restore failed` and refuses startup with the failure message, and serve exits 1. `ServerResourceOwner.construct` retains and rethrows construction failures, and `runServer` rethrows unexpected failures after unwrapping opener failures when present.

Both drain tests check that no handles remain idle after the borrower returns. A poisoned wakeup also leaves close
waiting for the active lease. The failed-BEGIN finalization scenario now also runs on an exclusive memory lease.
A discarded memory handle returns a typed unavailable error on the next checkout. Pooled opener errors and panics
release both autocommit and write reservations, allowing a new checkout and close on the same thread. A busy timeout
beyond the signed 32-bit millisecond limit returns `StoreError`.

On initialization unwind, the warning logs the primary close failure once and each suppressed failure once in order.
The initialization and close failure seams are crate-visible for factory tests.

- Kotlin's file driver makes `close` a no-op and later statements reopen connections, and Rust waits for outstanding leases, closes the handles, refuses later leases with `Connection is closed`, and returns the completed close result on repeated calls.
- During a memory transaction, another thread uses Kotlin's shared connection and joins the open transaction, and in Rust it waits for the lease to return.
- A same-thread borrower can use Kotlin's shared memory connection and join any open transaction, and Rust rejects a second lease on that thread even outside a write.
- After a failed END or ROLLBACK on memory, Kotlin retains the shared connection and its database contents, and Rust discards the connection and loses the database.
- Kotlin's `IN_MEMORY` opens a private temporary database with `jdbc:sqlite:`, and Rust uses a private `:memory:` database.

## Writable and in-memory database factory

The generated `DatabaseFactory.createDatabase` adapter wiring has no Rust counterpart. Existing repositories map the
16-byte BLOB ids, NFC paths, validated root names and identity-issue sentinels at their statement boundaries.
Exclusive fresh-file and origin initialization were retired with desktop enrollment.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| SQLDelight build verification | verifyMigrations and current query preparation | `database_factory::tests::every_committed_schema_migrates_to_the_fresh_structure`, `sq::tests::all_91_labeled_queries_prepare_on_a_factory_created_file`, `sq::tests::all_91_labeled_queries_prepare_on_a_copy_of_schema_18` | Opens and compares all 18 committed baselines with a fresh schema, including ordered columns, indexes and ordered index keys, with direction and collation. Prepares all 91 labels on the fresh file and the copied v18 control. |
| DatabaseFactory.kt | Writable negative version refusal | `database_factory::tests::writable_open_refuses_a_negative_schema_without_touching_the_file` | Rust-only owner ruling. Checks the typed refusal, original header and contents, and absence of sidecars after the refusal. The read-only opener then serves the version 0 stand-in with an empty `id_map` from the same negative-version fixture, whose bytes stay unchanged and whose directory contains only the database file. |
| DatabaseFactory.kt | Version zero with existing tables | `database_factory::tests::version_zero_with_tables_rolls_back_the_ddl_collision` | Rust-only test. A late table collision leaves the original DDL, file bytes, data and version intact. |
| DatabaseFactory.kt | Fresh writable and private in-memory setup | `database_factory::tests::fresh_file_uses_current_ddl_and_leaves_the_header_untouched_on_reopen`, `database_factory::tests::in_memory_open_has_current_schema_and_retains_its_bytes_across_leases` | Rust-only tests. Pins directory creation, current DDL, header mode, unchanged v18 reopen, memory schema lifetime, and both connection pragmas. Memory keeps the unstamped version used by Kotlin. |
| DatabaseFactory.kt | Read-only fallback for an older schema | `database_factory::tests::an_old_schema_uses_an_empty_current_schema` | Rust-only test. A v17 file with seeded `app_meta` data yields a stand-in with an empty `app_meta`, a version 0 header and the same schema as the v18 baseline. |
| DatabaseFactory.kt | Read-only preservation of an older file | `database_factory::tests::an_old_schema_leaves_the_file_and_directory_unchanged` | Rust-only test. The v17 file's bytes and its directory entries are unchanged while the stand-in is open and after it closes. |
| DatabaseFactory.kt | Read-only fallback for a missing database | `database_factory::tests::a_missing_database_uses_memory_without_creating_its_parent` | Rust-only test. An absent database under an absent parent yields an in-memory stand-in with an empty `id_map`. The parent stays absent and the fixture directory stays empty after close. |
| DatabaseFactory.kt | Read-only version query failure | `database_factory::tests::a_failed_read_only_version_query_preserves_the_sqlite_error_and_file` | Rust-only test. A non-SQLite file produces the primary SQLite `NotADatabase` error with no suppressed cleanup errors. The file bytes stay unchanged and no side files are created. |
