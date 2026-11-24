# Ledger: store/discussion

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| DiscussionDbTest.kt | a schema version mismatch drops and recreates | discussion/jdbc_discussion_rows.rs `a_schema_version_mismatch_drops_and_recreates` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | the page cap counts ok unreadable and failed rows with that page id | discussion/jdbc_discussion_rows.rs `the_page_cap_counts_ok_unreadable_and_failed_rows_with_that_page_id` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | a moved page never hides the new page's discussions | discussion/jdbc_discussion_rows.rs `a_moved_page_never_hides_the_new_pages_discussions_on_sqlite` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | a page lists in keyset pages of 200 | discussion/jdbc_discussion_rows.rs `a_page_lists_in_keyset_pages_of_200_on_sqlite` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | apply replaces entries and drops a stale match | discussion/jdbc_discussion_rows.rs `apply_replaces_entries_and_drops_a_stale_match` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | a failed apply keeps the last known page | discussion/jdbc_discussion_rows.rs `a_failed_apply_keeps_the_last_known_page` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | a match that does not decode is a miss | discussion/jdbc_discussion_rows.rs `a_match_that_does_not_decode_is_a_miss` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | a reversed exact cache range is a miss | discussion/jdbc_discussion_rows.rs `a_reversed_exact_cache_range_is_a_miss` | Ported with the same inputs and assertions against real file-backed SQLite, including the literal Exact range (4, 8) before corrupting the cache. |
| DiscussionDbTest.kt | a reversed moved cache range is a miss | discussion/jdbc_discussion_rows.rs `a_reversed_moved_cache_range_is_a_miss` | Ported with the same inputs and assertions against real file-backed SQLite, including the literal Moved range (8, 8) before corrupting the cache. |
| DiscussionDbTest.kt | a reversed ambiguous cache range is a miss | discussion/jdbc_discussion_rows.rs `a_reversed_ambiguous_cache_range_is_a_miss` | Ported with the same inputs and assertions against real file-backed SQLite, including literal Ambiguous count 2, candidates (4, 8) and (8, 8), and truncated false before corrupting the cache. |
| DiscussionDbTest.kt | a late match write cannot recreate a deleted discussion cache row | discussion/jdbc_discussion_rows.rs `a_late_match_write_cannot_recreate_a_deleted_discussion_cache_row` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | try writing returns null while the lock is held | discussion/jdbc_discussion_rows.rs `try_writing_returns_null_while_the_lock_is_held` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbTest.kt | an interrupted reader returns its connection before close | not applicable | Nothing in the Rust server interrupts threads. Loan return on error and unwind is covered independently. |
| DiscussionDbNativeTest.kt | schemaVersionMismatchDropsAndRecreatesTables | discussion/jdbc_discussion_rows.rs `schema_version_mismatch_drops_and_recreates_tables` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbNativeTest.kt | upsertThenPageCountRoundTripsUnderWal | discussion/jdbc_discussion_rows.rs `upsert_then_page_count_round_trips_under_wal` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbNativeTest.kt | injectedTriggerFailureSurfacesAsPersistenceFailure | discussion/jdbc_discussion_rows.rs `injected_trigger_failure_surfaces_as_persistence_failure` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbNativeTest.kt | deletedDiscussionRejectsLateMatchWrite | discussion/jdbc_discussion_rows.rs `deleted_discussion_rejects_late_match_write` | Ported with the same inputs and assertions against real file-backed SQLite. |
| DiscussionDbNativeTest.kt | reversedCachedRangesAreMisses | discussion/jdbc_discussion_rows.rs `reversed_cached_ranges_are_misses` | Ported with the same inputs and assertions against real file-backed SQLite. Exact, Moved and Ambiguous expectations are literal values as in Kotlin; the fixture supplies reversed cache inputs only. |
| DiscussionBootTest.kt | a database that cannot open refuses to serve | plainbase-testkit/tests/discussion_boot.rs `a_database_that_cannot_open_refuses_to_serve` | Checks the typed IO cause from an injected opener. Real SQLite write-denial triggers then make boot fail while preserving the existing discussion row. |
| DiscussionUnsyncedTest.kt | publishing reads under the writer lock | plainbase-testkit/tests/discussion_unsynced.rs `publishing_reads_under_the_writer_lock` | The publication read callback observes same-thread ownership of the real database writer lock and a missing read leaves no row. |
| DiscussionReparseInterleavingTest.kt | a re-parse reads under the row lock | plainbase-testkit/tests/discussion_reparse_interleaving.rs `a_re_parse_reads_under_the_row_lock` | Checks same-thread ownership of the real discussion database writer lock during the full read, then observes an incomplete apply. Raw writer ownership has independent Rust coverage. |
| DiscussionCancellationTest.kt | interrupted JDBC reader acquisition stops indexed queries before file fallback | not applicable | Thread interruption has no Rust counterpart. |

Rust-only tests live in `discussion_db::tests`: creates_the_schema_and_configures_every_connection;
metadata_storage_classes_use_jdbc_text_coercion (six external fixture cases);
a_failed_schema_rebuild_rolls_back_drops_and_closes_the_writer; malformed_metadata_fails_instead_of_rebuilding;
acquisition_failure_closes_every_earlier_connection_in_order;
setup_failure_closes_itself_then_earlier_connections_and_keeps_cleanup_failures;
cleanup_does_not_suppress_the_primary_onto_itself;
close_joins_a_borrowed_reader_before_closing_the_writer;
close_joins_the_active_writer_after_all_readers;
close_keeps_the_first_failure_and_attempts_every_connection;
the_fifth_reader_waits_for_a_returned_connection;
try_writing_refuses_contention_without_calling_the_block;
writer_reentry_and_close_inside_access_return_errors_without_deadlocking;
block_errors_and_unwinding_return_loans_and_release_writer_ownership;
non_sql_block_errors_pass_through_unchanged.

`drop_backstop_distinguishes_partial_construction_from_an_unclosed_database` uses two external message cases and
the shared Warnings subscriber, Interest::sometimes() and its dispatch guard. It exercises constructor unwind and
dropping a complete database without close, with two and five failed closes respectively. The previous message
fails the complete-database case. Constructed connections now retain their lifecycle state for the Drop diagnostic.
The re-entry/close-inside-access test runs on an owned worker with a 10-second completion timeout; removing the
writer re-entry guard fails with that timeout instead of hanging. Construction cleanup uses three distinct external
failure messages, asserting both source identity and order: failed second reader, writer, first reader. Reversing
the earlier-acquisition cleanup loop fails on the writer/first-reader message comparison.

## API and error boundaries

`DiscussionDb::{new, with_connection_opener}` and `close` return `StoreError` retaining the original acquisition,
IO or SQL source. These failures reach the server resource owner, not the runtime row persistence catch:
construction runs inside `ServerResourceOwner.construct("discussion database")` (DiscussionModule), which retains
the failure, rolls back and rethrows, so the server refuses to start; close is the `DISCUSSION_DATABASE` phase
entry, whose failure is retained as a resource cleanup failure and logged as "closing discussion database failed".
Connection lifecycle and ordered suppressed failures reuse the search store's existing helpers,
re-exported as `DiscussionDbConnection` and `DiscussionDbCleanupFailure`.

`writing`, `try_writing` and `read` accept fallible blocks and preserve their error type, requiring only
`From<DiscussionPersistenceFailure>`. Blocks map actual SQL errors with `DiscussionPersistenceFailure::new`;
non-SQL validation errors are not wrapped. DiscussionReparser rethrows persistence failures for one-discussion
reparsing; AnchorPrecompute marks the root unsynced on persistence failure and retries other failures.
Neither condition is converted to ServiceError::Internal here. These are the Kotlin catch-by-type boundaries.

Writer callers were traced through JdbcDiscussionRows, DiscussionReparser, SyncedDiscussionIndex, AnchorMatches,
AnchorPrecompute and DiscussionBoot: they pass the existing writer through nested work without reacquiring it.
Fairness is intentionally not retained. A same-thread guard refuses writer re-entry with an SQLite API-misuse
persistence error rather than hanging. `is_write_locked_by_current_thread` supplies the existing lock-ownership
observation; the raw mutex stays private. Recorded deviations, all returning `Err`: a read after close, a
repeated close and a close inside a read hang in the JVM server's `readers.take()`; a close inside a write
succeeds there through the reentrant lock; a read that starts while close is joining may still borrow a returned
reader there; `writing` and `tryWriting` after close still run the block there and fail only at its first SQL
call, so a block without SQL (`withRowsWrite { sync.clearIf(...) }`) succeeds, while Rust refuses before the block
runs. The JVM resource owner closes phases in enum order (`runOverallCleanup`), so HTTP and the SCHEDULER phase
(re-parse executor, anchor pre-compute, whose `ExecutorAlarm.close` waits for a running action) close before
`DISCUSSION_DATABASE`; no production caller reaches these paths while the Rust resource owner keeps that order (pinned by `plainbase-lifecycle` `server_resource_owner::tests::the_discussion_database_closes_after_the_scheduler_and_before_search` and its order recorder).
Runtime SQL causes remain rusqlite errors; connection misuse causes use SQLITE_MISUSE.

Applied hazards: retain SQLite discovery/cleanup order, native filesystem paths and parent creation, atomic schema
rebuild and cleanup/source ordering, non-reentrant mutex ownership and poison recovery, shared failure identity
for self-suppression. Metadata uses the shared JDBC coercion readers, including INTEGER/BLOB text conversion.
The other string, regex, normalization, numeric and parser hazards do not occur in this file.

## Row adapter

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| domain/discussion/RowDerivationTest.kt | identity is stored as a digest and an overlong page path as null | discussion/jdbc_discussion_rows.rs `identity_is_stored_as_a_digest_and_an_overlong_page_path_as_null_on_sqlite` | Completes the domain ledger's adapter deferral: the same records are derived, written and read back through SQLite. |
| frameworks/discussion/DiscussionProjectionNativeTest.kt | clippedUnicodeColumnsSurviveJdbcReopen | discussion/jdbc_discussion_rows.rs `clipped_unicode_columns_survive_jdbc_reopen` | Ported with the same encoded record, derivation and SQLite apply/reopen path. The reopened row has starterLabel `é` repeated 128 times, quotePreview U+1F600 repeated 64 times, starterKind `human`, and a label of at most 256 bytes. No LocalDiscussionStore is needed. |
| frameworks/discussion/DiscussionProjectionNativeTest.kt | metadataScanEnforcesGlobalSymlinkAndTooManyPrecedence | plainbase-fs `local_discussion_store::tests::metadata_scan_enforces_global_symlink_and_too_many_precedence` | Creates the marker through the real store, then checks comment-link, count and marker-link precedence. |
| frameworks/discussion/DiscussionProjectionNativeTest.kt | knownEntryReadKeepsNoFollowGuards | plainbase-fs `local_discussion_store::tests::known_entry_read_keeps_no_follow_guards` | Creates the marker through the real store, then checks known-entry reads with leaf and directory symlinks. |

The existing domain/discussion ledger keeps its original ownership. Its two PageAttachment fake-backed rows now have
`_on_sqlite` twins above. The digest/path derivation row is completed above. Other service tests
remain deferred on the filesystem world or other integration harnesses. The local store implements DiscussionStore.
The interrupted-reader row is not applicable: nothing in the Rust server interrupts threads.

`JdbcDiscussionRows::new(Arc<DiscussionDb>) -> Self` implements the public `DiscussionRows` API:
`write`, `try_write`, `page_count`, `row`, `entry`, `on_page_raw`, `ids`, `rows_after`, `cached`.
The writer handed to each body implements `truncate`, `apply(ApplicableUpdate, ...)`, `store_match`.
Private helpers handle deletes, failed rows, upserts, entry inserts, row decoding and cache codecs.
`ApplicableUpdate` rules out unknown observations before adapter entry; no input-triggered panic
or unknown-update refusal path is needed in the adapter.

SQL body failures retain the original rusqlite error directly as the source of
`DiscussionPersistenceFailure`. The shared transaction helper's BEGIN/COMMIT/ROLLBACK failures
retain their full rusqlite source chain through StoreError. No adapter error is converted into a
service error. The caller boundaries remain DiscussionReparser's persistence rethrow and
AnchorPrecompute's persistence-unsynced versus decode-retry split; DiscussionReads,
AnchorMatches and SyncedDiscussionIndex mark failed row/cache reads unsynced. Invalid stored
root/discussion identities return RowReadError::Decode, while invalid stored page IDs, paths
and entry names return RowReadError::Persistence with the original refusal text.

Additional Rust tests cover racy-stamp omission, explicit same-anchor invalidation, first failed
rows, atomic rollback of entry replacement/delete/truncate, the ambiguous-candidate encoding
cap, ids/rows_after cursor and root isolation, JDBC storage-class coercion and typed corrupt-row
failures. Cache decoding is checked against 50 JVM-generated cases in
`tests/fixtures/discussion-rows/matches.tsv`, including plus/Unicode line numbers, ASCII-only
range/count patterns, signed overflow, whole-string matches, line terminators, empty and
reversed ranges, 20/21 candidates and corrupt cache misses. MatchOracle.java beside the corpus
states how to regenerate it. The three native reversed-range cases and coercion SQL are external
fixtures too; both table corpora assert their case counts.

Applied translation concerns: byte ranges stay byte ranges; SQLite owns order and keyset
comparisons; regex acceptance is whole-string ASCII for ranges/counts but signed-long parsing
uses the shared Kotlin-compatible helper for line placements; cached candidates retain input
order and cap at 20; signed narrowing for JDBC getInt retains the low 32 bits; stored bytes and
numeric conversions use the shared row helpers. No case mapping, whitespace trimming, line
splitting, filesystem move, reflection or thread interruption occurs in this adapter. The
existing database owns connection lifetime, lock semantics and poison recovery.

Validation mutation: temporarily replaced `DiscussionPersistenceFailure::new(error)` in
`persistence` with `DiscussionPersistenceFailure::new(error.to_string())`.
`injected_trigger_failure_surfaces_as_persistence_failure` went red at its rusqlite-cause
assertion (0 passed, 1 failed). Restored by editing the constructor argument back to `error`.

## Boot restore and reconcile helpers

No Kotlin test declarations or assertion gaps are assigned to these helpers. The boot integration
tests have their own section. The in-module Rust tests in `discussion_boot.rs` drive the private
helpers through fake history and store ports, the shared full-read permit and the write monitor.
They cover tombstone proof and restore order, exact change bytes, entry and commit order, commit
identity and message, outcome log levels and cause chains, and typed error propagation.

`DiscussionBoot::restore_tombstones` and `reconcile_batch` return `DiscussionBootError` for the
boot runner's per-root error handling. Store I/O, unavailability and history errors retain their
types and messages. `NotCommitted` and `Unknown` warn with the full cause chain and reconciliation
continues. The boot runner owns truncation, root selection, the visit and trailing batch, and
per-root unsynced handling.

Validation mutation: bypassing the comparison with the target's HEAD blob made
`a_tombstone_with_a_different_head_blob_is_never_restored` fail with one restore call where it
expected zero. Restored the comparison by editing the helper.

The lock tests verify that reconciliation reads from the permit's store, reaches hashing while the
monitor is held by another thread, and can reacquire the permit during commit. The 100 ms absence
checks for permit acquisition during hashing and for commit while the monitor is held are one-sided.
A descheduled contender or worker can let a missing lock pass unnoticed.

Fixed directory segments, typed discussion IDs and typed entry names make directory and child-path
validation errors unreachable. The `Path` variant exists only to return a typed error instead of panicking.

`restore_tombstones` and `reconcile_batch` are private and are called by the boot runner.
The helper tests exercise them in place, independently of the integration tests.

## Boot run integration

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| DiscussionBootTest.kt | deleting discussions db loses nothing | plainbase-testkit/tests/discussion_boot.rs `deleting_discussions_db_loses_nothing` | Builds two real writer discussions and an incomplete markerless discussion, then compares rows, entries, and cached matches across deleting and reopening the SQLite database. |
| DiscussionBootTest.kt | a removed root's rows are dropped by the boot truncate | plainbase-testkit/tests/discussion_boot.rs `a_removed_roots_rows_are_dropped_by_the_boot_truncate` | Seeds a removed root in SQLite, runs with no editable root, and observes the row is gone. |
| DiscussionBootTest.kt | a complete entry converges when its sibling is incomplete | plainbase-testkit/tests/discussion_boot.rs `a_complete_entry_converges_when_its_sibling_is_incomplete` | Records the exact marker put, commit message, and outcome with a real oversized sibling file. |
| DiscussionBootTest.kt | a boot step failure unsyncs only that root | plainbase-testkit/tests/discussion_boot.rs `a_boot_step_failure_unsyncs_only_that_root` | Injects a residue sweep IO failure and checks its cause, the second root's original sync generation, and that the second root's rows were rebuilt. |
| DiscussionBootTest.kt | a symlinked collection is unsynced across delete and restart | plainbase-testkit/tests/discussion_boot.rs `a_symlinked_collection_is_unsynced_across_delete_and_restart` | Uses a disk symlink and reopened SQLite database. Asserts the symlink cause, failed root listing, and unknown facts on both runs. |
| DiscussionBootTest.kt | an unreadable discussion at boot is failed and the root is synced | plainbase-testkit/tests/discussion_boot.rs `an_unreadable_discussion_at_boot_is_failed_and_the_root_is_synced` | Injects a marker read IO failure in the real store. Checks the failed row, synced state, and unknown facts from the healthy read adapter. |
| DiscussionBootTest.kt | a failing commit at boot skips only that discussion | plainbase-testkit/tests/discussion_boot.rs `a_failing_commit_at_boot_skips_only_that_discussion` | Records failed, uncertain, and successful commits against real files. Asserts all paths, two warnings naming their discussions, and the synced root. |
| DiscussionBootTest.kt | boot removes only empty discussion directories | plainbase-testkit/tests/discussion_boot.rs `boot_removes_only_empty_discussion_directories` | Asserts the empty directory is gone, operator bytes survive, and the markerless directory has an incomplete row. |
| DiscussionBootTest.kt | boot sweeps only aged temps | plainbase-testkit/tests/discussion_boot.rs `boot_sweeps_only_aged_temps` | Sets 48-hour-old and current modification times against a fixed clock and checks both paths after boot. |
| DiscussionBootTest.kt | an unavailable root at boot is unsynced and never an empty listing | plainbase-testkit/tests/discussion_boot.rs `an_unavailable_root_at_boot_is_unsynced_and_never_an_empty_listing` | Marks an existing root unavailable before boot, then checks its unsynced cause, unavailable list and detail, and unknown facts. |
| DiscussionBootTest.kt | a root found corpus missing after boot never serves an empty listing | plainbase-testkit/tests/discussion_boot.rs `a_root_found_corpus_missing_after_boot_never_serves_an_empty_listing` | Boot indexes an existing root first. Marking the corpus missing then makes list and detail unavailable and facts unknown. |
| DiscussionBootTest.kt | a noop history root is not swept | plainbase-testkit/tests/discussion_boot.rs `a_noop_history_root_is_not_swept` | A real marker and disabled recording history yield no HEAD lookup or attempted commit. |
| DiscussionBootTest.kt | an unknown git answer keeps the tombstone | plainbase-testkit/tests/discussion_boot.rs `an_unknown_git_answer_keeps_the_tombstone` | Purges the real marker and verifies two inconclusive HEAD lookups, the absent marker, and the retained tombstone. |
| DiscussionBootTest.kt | an unverifiable head skips the sweep | plainbase-testkit/tests/discussion_boot.rs `an_unverifiable_head_skips_the_sweep` | Exercises a real offline marker, one inconclusive HEAD lookup, zero commits, and a synced root. |
| DiscussionBootTest.kt | a tombstone is kept when HEAD has a different blob for its path | plainbase-testkit/tests/discussion_boot.rs `a_tombstone_is_kept_when_head_has_a_different_blob_for_its_path` | Purges the real file and supplies a mismatched HEAD blob. The marker stays absent, the tombstone remains, and no commit is attempted. |
| DiscussionBootTest.kt | disabled and all-disabled boot skip per-root stores and history while global rows truncate | plainbase-testkit/tests/discussion_boot.rs `disabled_and_all_disabled_boot_skip_per_root_stores_and_history_while_global_rows_truncate` | Checks unchanged authoritative bytes and zero disabled-root store and history calls. Reseeds both tables before a separate all-disabled boot and proves both truncate. |

`a_boot_panic_unsyncs_the_root_and_continues_with_the_next` covers a contained sweep panic.
`a_retained_visitor_break_skips_the_trailing_batch` checks that a retained visitor break skips the pending batch.
`visitor_io_returns_failed_runs_the_trailing_batch_then_marks_unsynced` checks that a failed visit retries the pending batch before marking the root unsynced.
`a_root_lost_during_boot_is_unavailable_before_it_is_unsynced` observes unavailability before the unsynced callback runs.
