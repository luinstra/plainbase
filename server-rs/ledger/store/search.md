# Ledger: store/search

One row per assigned Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/`.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/search/SearchDbConstructionTest.kt | should preserve a CREATE TABLE failure and close the acquired writer exactly once | `search_db::tests::should_preserve_a_create_table_failure_and_close_the_acquired_writer_exactly_once` | Same real-connection statement failure, primary identity, one close and suppressed writer failure. Shared errors retain throwable identity inside the StoreError source. |
| frameworks/search/SearchDbConstructionTest.kt | outer cleanup preserves its primary close failure and closes later readers | `search_db::tests::outer_cleanup_preserves_its_primary_close_failure_and_closes_later_readers` | Same writer, first reader and failing later reader; writer close raises the same shared primary, without self-suppression. All close once. |
| frameworks/search/SearchDbConstructionTest.kt | failed reader cleanup preserves its primary when its real close throws the same instance | `search_db::tests::failed_reader_cleanup_preserves_its_primary_when_its_real_close_throws_the_same_instance` | Same three connections; later reader setup and close fail with the same primary, without self-suppression. |
| frameworks/search/SearchDbConstructionTest.kt | should close a real connection when PRAGMA setup fails immediately after acquisition | `search_db::tests::should_close_a_real_connection_when_pragma_setup_fails_immediately_after_acquisition` | Same first PRAGMA failure and distinct suppressed close failure; real connection closes once. |
| frameworks/search/SearchDbConstructionTest.kt | should close every fully constructed connection when one reader close fails | `search_db::tests::should_close_every_fully_constructed_connection_when_one_reader_close_fails` | Same five connections, primary first-reader failure, then suppressed second-reader and writer failures in that order. |
| frameworks/search/SearchDbConstructionNativeTest.kt | a later reader setup failure closes every acquired connection exactly once in the native image | `search_db::tests::a_later_reader_setup_failure_closes_every_acquired_connection_exactly_once_in_the_native_image` | Same real-connection inputs, primary identity and close assertions; runs in the Rust test executable, not GraalVM. |
| frameworks/search/SearchDbConstructionNativeTest.kt | a fully constructed close failure does not skip later JDBC connections in the native image | `search_db::tests::a_fully_constructed_close_failure_does_not_skip_later_jdbc_connections_in_the_native_image` | Same native-twin failure messages and five-connection cleanup order; runs in the Rust test executable, not GraalVM. |
| frameworks/search/SearchDbTest.kt | self-healing: delete search.db (provider closed), reopen, sync repopulates fully from the snapshot | deferred | Needs the unported IndexHarness (testkit) and Fts5SearchProvider (`fts5_search_provider.rs` is a stub). |
| frameworks/search/SearchDbTest.kt | schema_version mismatch on open: every table is dropped and recreated, index state gone | deferred | Needs the unported Fts5SearchProvider (`index`, `indexedState`, `search`; `fts5_search_provider.rs` is a stub). Rust-only direct SQL schema reset coverage does not count as this port. |
| frameworks/search/SearchDbTest.kt | a matching schema_version on open preserves the index (no gratuitous drop) | deferred | Needs the unported Fts5SearchProvider (`index`, `search`; `fts5_search_provider.rs` is a stub). Rust-only direct SQL preservation coverage does not count as this port. |
| frameworks/search/SearchDbTest.kt | §4 hard rule: search.db is a separate file; deleting it never touches app state | deferred | Needs the unported ConfigLoader, DatabaseFactory and Fts5SearchProvider (`config_loader.rs`, `database_factory.rs` and `fts5_search_provider.rs` are stubs). |
| frameworks/search/Fts5RebuildExclusionTest.kt | 600 rooted exclusions publish the expected carried and fresh corpus under a 999-variable writer limit | deferred | Needs the unported Fts5SearchProvider for rebuild, indexedState and search. Direct helper coverage does not establish publication behavior. |
| frameworks/search/Fts5RebuildExclusionTest.kt | all selected exclusion sizes preserve rooted carry, supersession, and primary/trigram search state | deferred | Needs the unported Fts5SearchProvider and its carry/publication/search behavior. |
| frameworks/search/Fts5RebuildExclusionTest.kt | helper stages exact fixed-shape batches and clears every requested size | deferred | Assigned to the later provider test work; its withOwnedProvider harness needs the unported Fts5SearchProvider. Rust-only direct SearchDb coverage checks all six sizes and two-variable statements; rusqlite executes immediately and has no JDBC batch queue or exact batch-size introspection counterpart. |
| frameworks/search/Fts5RebuildExclusionTest.kt | null is unrestricted, empty carries, and a later explicit empty set does not reuse exclusions | deferred | Needs the unported Fts5SearchProvider; None versus an explicit empty retirement set belongs to rebuild. |
| frameworks/search/Fts5RebuildExclusionTest.kt | a failed second population batch restores the sentinel and the same writer retries cleanly | deferred | Needs the unported Fts5SearchProvider to assert the old search corpus survives. Supplemental direct helper coverage injects failure after 256 inserts, checks TEMP rollback and retries. |
| frameworks/search/Fts5RebuildExclusionTest.kt | a publication failure after carry rolls back the old corpus and a different-set retry commits | deferred | Needs the unported Fts5SearchProvider for carry, generation publication and search assertions. |
| frameworks/search/Fts5RebuildExclusionTest.kt | the first failed explicit rebuild rolls back TEMP creation and the next explicit rebuild recreates it | deferred | Needs the unported Fts5SearchProvider and its producer failure path. Supplemental direct helper coverage checks transactional TEMP creation rollback and recreation. |
| frameworks/search/Fts5RebuildExclusionTest.kt | a reader during an explicit rebuild observes the complete old result until the commit | deferred | Needs the unported Fts5SearchProvider and its search/publication concurrency behavior. |
| frameworks/search/Fts5RebuildExclusionTest.kt | a reader transaction keeps its old WAL snapshot across the writer commit | deferred | Needs the unported Fts5SearchProvider to rebuild generations and inspect page rows. |
| frameworks/search/Fts5RebuildExclusionTest.kt | TEMP exclusion state is writer-local, transient across reopen, and empty after publication | deferred | Needs the unported Fts5SearchProvider to assert publication/search behavior. Supplemental direct helper coverage checks writer locality, absence from main and transience across reopen. |
| frameworks/search/Fts5RebuildExclusionNativeTest.kt | 600 rooted exclusions and null-empty distinction work in the native image | deferred | Needs the unported Fts5SearchProvider for rebuild, indexedState and search (`fts5_search_provider.rs` is a stub). Assigned to the exclusion test work after the provider, with its 999-variable `set_limit` (dev-only `limits` feature). |
| frameworks/search/Fts5RebuildExclusionNativeTest.kt | metadata publication failure rolls back TEMP rows and different-set retries succeed natively | deferred | Needs the unported Fts5SearchProvider for rebuild, the publication trigger path, indexedState and search (`fts5_search_provider.rs` is a stub). |

Rust-only checks in `search_db::tests`:

- `close_blocks_until_a_borrowed_reader_returns`: holds one reader, observes the other three actually close,
  verifies close and the writer still wait, then releases the reader and verifies all five close once.
- `every_connection_uses_wal_and_the_5000_ms_busy_timeout`: queries both settings on the writer and each reader.
- `schema_reset_drops_foreign_quoted_and_fts_shadow_tables_and_matching_version_preserves_data`: direct SQLite
  inserts, unicode61 and trigram matching, preserved matching schema, reset mismatched schema, quoted foreign table
  removed, metadata reset, and no root column on FTS.
- `transaction_commits_success_rolls_back_error_and_panic_and_restores_autocommit`: real SQLite commit and rollback
  with result/error/panic preservation and autocommit restoration.
- `reader_returns_after_error_and_panic_and_writer_recovers_after_panic`: the finally/monitor release paths.
- `a_late_schema_creation_failure_rolls_back_and_closes_the_writer`: a failure after partial DDL leaves no tables.

Rust-only checks in `fts5_rebuild_exclusions::tests`:

- `stage_and_clear_every_requested_size_with_only_two_sql_variables`: stages and clears 0, 1, 255, 256, 257 and
  600 rows on a SearchDb writer under a two-variable limit; every stage first replaces existing rows.
- `stage_preserves_supplied_order_root_qualification_and_uuid_blob_bytes`: preserves caller insertion order,
  distinguishes the same UUID across roots, and checks raw stored BLOB bytes against UUID text.
- `failed_population_restores_the_sentinel_and_the_same_writer_retries`: a trigger fails insertion 257,
  the caller's transaction restores the prior TEMP rows, the SQL error cause survives and a 600-row retry clears.
- `temp_state_is_writer_local_non_durable_and_creation_rolls_back`: failed first creation rolls back,
  retry creates the table, readers and main cannot see it, reopening loses it, and empty stage recreates it.
- `clear_requires_an_existing_temp_table_and_preserves_the_sql_error`: clear does not silently create state.

The size matrix and rooted UUID cases are loaded from `tests/fixtures/rebuild-exclusions/` and assert six and
three cases respectively. These are direct SQLite cases, not a JVM oracle corpus. No Kotlin test is claimed
ported here; all twelve provider-harness rows (ten JVM, two native) remain deferred to the provider test work.
