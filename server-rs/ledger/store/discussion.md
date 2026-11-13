# Ledger: store/discussion

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| DiscussionDbTest.kt | a schema version mismatch drops and recreates | deferred | Assigned to st-discussion-rows; constructs unported JdbcDiscussionRows. Raw schema recreation covered additionally by metadata_storage_classes_use_jdbc_text_coercion. |
| DiscussionDbTest.kt | the page cap counts ok unreadable and failed rows with that page id | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a moved page never hides the new page's discussions | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a page lists in keyset pages of 200 | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | apply replaces entries and drops a stale match | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a failed apply keeps the last known page | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a match that does not decode is a miss | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a reversed exact cache range is a miss | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a reversed moved cache range is a miss | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a reversed ambiguous cache range is a miss | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | a late match write cannot recreate a deleted discussion cache row | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbTest.kt | try writing returns null while the lock is held | deferred | Assigned to st-discussion-rows because the Kotlin test calls JdbcDiscussionRows. Raw lock contention has Rust-only coverage in try_writing_refuses_contention_without_calling_the_block. |
| DiscussionDbTest.kt | an interrupted reader returns its connection before close | not applicable | Nothing in the Rust server interrupts threads. Loan return on error and unwind is covered independently. |
| DiscussionDbNativeTest.kt | schemaVersionMismatchDropsAndRecreatesTables | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbNativeTest.kt | upsertThenPageCountRoundTripsUnderWal | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbNativeTest.kt | injectedTriggerFailureSurfacesAsPersistenceFailure | deferred | Requires JdbcDiscussionRows; st-discussion-rows, including the matching domain ledger deferral. |
| DiscussionDbNativeTest.kt | deletedDiscussionRejectsLateMatchWrite | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionDbNativeTest.kt | reversedCachedRangesAreMisses | deferred | Requires JdbcDiscussionRows; st-discussion-rows. |
| DiscussionBootTest.kt | a database that cannot open refuses to serve | deferred | Full test also requires unported DiscussionBoot and its service fixture. The constructor-only arm is additionally covered in acquisition_failure_closes_every_earlier_connection_in_order, including its IO cause. |
| DiscussionUnsyncedTest.kt | publishing reads under the writer lock | deferred | Requires JdbcDiscussionRows and LocalDiscussionStore. The raw ownership predicate is covered by writer_reentry_and_close_inside_access_return_errors_without_deadlocking. |
| DiscussionReparseInterleavingTest.kt | a re-parse reads under the row lock | deferred | Requires JdbcDiscussionRows and LocalDiscussionStore; raw writer ownership has independent Rust coverage. |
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
`DISCUSSION_DATABASE`; no production caller reaches these paths while the Rust resource owner keeps that order.
Runtime SQL causes remain rusqlite errors; connection misuse causes use SQLITE_MISUSE.

Applied hazards: retain SQLite discovery/cleanup order, native filesystem paths and parent creation, atomic schema
rebuild and cleanup/source ordering, non-reentrant mutex ownership and poison recovery, shared failure identity
for self-suppression. Metadata uses the shared JDBC coercion readers, including INTEGER/BLOB text conversion.
The other string, regex, normalization, numeric and parser hazards do not occur in this file.
