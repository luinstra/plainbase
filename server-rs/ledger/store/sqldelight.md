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

One row per assigned Kotlin test. File names identify the JVM or native source set by class name.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| SqliteBusyBeginImmediateTest.kt | stock SQLDelight driver should report SQLITE_BUSY for the same race | deferred | st-cross: the assertion exercises IdMap.bind (`sql_delight_id_map_repository.rs` is still a stub) and the stock SQLDelight driver. The deferred-begin differential is kept here: with `BEGIN DEFERRED` in place of `BEGIN IMMEDIATE`, `a_read_only_transaction_waits_at_begin_until_the_writer_releases`, `a_second_connection_begin_immediate_waits_out_the_1000_ms_timeout` and `a_failed_begin_leaves_the_same_native_worker_transaction_clean` fail. |
| SqliteBusyBeginImmediateNativeTest.kt | a file-backed bind waits for a real writer in the native image | deferred | st-cross: requires SqlDelightIdMapRepository.bind. Rust-only read-only transaction lock coverage runs here, without claiming to prove bind. |
| SqliteBusyBeginImmediateNativeTest.kt | a failed begin leaves the same native worker transaction clean | `begin_immediate_sqlite_driver::tests::a_failed_begin_leaves_the_same_native_worker_transaction_clean` | ported raw-SQL recovery row: same 3000 ms budget, paths, ids and rollback probe. The busy failure is asserted as rusqlite's `DatabaseBusy` code where Kotlin matches xerial's `[SQLITE_BUSY]` message text. Holder is a second real file connection; both worker transactions run on the test thread. |
| BeginImmediateSqliteDriverRecoveryTest.kt | should clean up when the opened BEGIN statement throws from close on threaded manager | `begin_immediate_sqlite_driver::tests::should_clean_up_when_the_opened_begin_statement_throws_from_close_on_threaded_manager` | ported with real file SQLite and an injected finalization failure after BEGIN/write; same write ids/paths, body exclusion, fresh second BEGIN and rollback assertions. D2 pools the clean connection instead of Kotlin's threaded close; JDBC proxy event identities do not apply. |
| BeginImmediateSqliteDriverRecoveryTest.kt | should clean up when the opened BEGIN statement throws from close on static manager | `begin_immediate_sqlite_driver::tests::should_clean_up_when_the_opened_begin_statement_throws_from_close_on_static_manager` | ported shared-connection recovery with an in-memory opener and the id_map schema needed by the original raw SQL. Same ids/paths and rollback assertions. Kotlin's static-manager selector actually opens a file through its proxy; Rust tests the retained memory connection directly. JDBC close failure is injected after successful real finalization, not reproduced by SQLite. |
| AppDbMigrationTest.kt | v2 baseline migrates to current: page_search dropped, checkpoint/dirty_page/api_tokens/subject_role/audit_log/users/sessions/setup_tokens/proposals created | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationTest.kt | v10 baseline migrates to v11 preserving EVERY affected table's data, all rows stamped root='main' | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationTest.kt | v14 baseline migrates to v15: three PKs re-key to (root, id), url_alias.target_root backfilled from the id's REAL root | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationTest.kt | v15 baseline migrates to v16: the retired_binding_id index is created, rows/schema otherwise unchanged | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationTest.kt | v16 baseline migrates to v17: id_map re-keys to UNIQUE(id, root), the row survives, a cross-root duplicate id is INSERTABLE | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationTest.kt | v17 baseline migrates to v18: root_observation gains binding_epoch defaulting 0, and the column increments | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationTest.kt | an interrupted migration rolls back whole: the DB stays intact at v10 and a retry after fixing succeeds | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationTest.kt | a HEALTHY install upgrades to v14 with an EMPTY limbo set - #22, the boot boundary the schema rows cannot prove | deferred | round 2: DatabaseFactory, startup and index harness are unported. |
| AppDbMigrationNativeTest.kt | a v10 database migrates to the current schema in-image with every row stamped main and UNIQUE(id, root) enforced | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationNativeTest.kt | a v16 database migrates to v17 in-image - the row survives and a cross-root duplicate id becomes INSERTABLE | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| AppDbMigrationNativeTest.kt | a v17 database migrates to v18 in-image - root_observation gains binding_epoch defaulting 0 and it increments | deferred | round 2: DatabaseFactory and migration/open paths are unported. |
| SchemaDowngradeGuardTest.kt | migrateOrClose throws the downgrade guard and closes the handle EXACTLY once | deferred | round 2: migrateOrClose and schema downgrade policy are unported. |
| SchemaDowngradeGuardTest.kt | migrateOrClose preserves the migration failure when the acquired driver close also fails | deferred | round 2: migrateOrClose and schema downgrade policy are unported. |
| SchemaDowngradeGuardTest.kt | migrateOrClose preserves a known migration SQL failure and closes its real connection | deferred | round 2: migrateOrClose and migration policy are unported. |
| SchemaDowngradeGuardNativeTest.kt | createDriver refuses a NEWER-schema database in-image | deferred | round 2: DatabaseFactory.createDriver and schema downgrade policy are unported. |
| SchemaDowngradeGuardNativeTest.kt | createReadOnlyDriver over a NEWER-schema file serves it file-backed in-image | deferred | round 2: DatabaseFactory.createReadOnlyDriver and open-path policy are unported. |
| SchemaDowngradeGuardNativeTest.kt | createReadOnlyDriver over a current-schema file serves a trivial SELECT in-image | deferred | round 2: DatabaseFactory.createReadOnlyDriver and open-path policy are unported. |


## Proposal repository

The repository tests below keep the Kotlin input rows and assertions. They use an AppDb over a disposable copy of
schema/18.db instead of DatabaseFactory's private in-memory database, because DatabaseFactory is not ported. The
concurrent test shares one repository and one file database, with a barrier to exercise two concurrent connections.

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
| nativeTest/frameworks/ktor/ProposalDtoNativeTest.kt | the proposals table exists in the migrated native DB | deferred | DatabaseFactory/migration creation is unported. Rust-only schema_18_contains_an_empty_proposals_table checks an empty copied schema and table name, without claiming migration execution. |

Rust-only controls: all eight CAS transitions over all six source statuses plus missing ids, with complete unchanged-column
assertions; nullable create rows and negative fractional-millisecond flooring; reconcile metadata preservation and zero
count; strict enum/domain decoding; wrong-storage-class reads through find_by_id, all and all_applying; eleven xerial
JDBC coercion oracle cases. Corpora and the Java regeneration program live in tests/fixtures/proposals/ and tests assert
case counts. This job names no additional Rust-only behavior in its plan entry.

Known type limit: the domain uses time::OffsetDateTime without large-dates, which supports years -9999 through 9999.
Kotlin Instant.fromEpochMilliseconds accepts the entire i64 millisecond range. A stored timestamp outside the Rust
range returns StoreError instead of Kotlin's successful decode; the corrupt-row corpus pins that refusal. Exact parity
there needs a coordinator-owned domain timestamp decision, not a repository-local replacement type.
