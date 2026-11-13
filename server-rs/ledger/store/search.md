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
