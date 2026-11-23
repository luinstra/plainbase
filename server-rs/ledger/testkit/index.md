# Ledger for testkit/index

The harness is a fixture, and these Rust-only checks exercise its wiring. The Kotlin tests that use the fixture retain their existing ledger rows.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | shared database lifetime | `index_harness::rebuild_and_write_share_persistent_bindings` | Checks file-backed bindings across rebuild, create and edit. The create hook sees the materialized binding and the write-ahead mark in the fixture database at commit time. Also checks rendered content, checkpoints, full and targeted FTS, journal clearance after create and edit, and explicit teardown. Splitting the pipeline's identity repository or its journal into a separate database made the create return `WrittenButUnindexed` with the corresponding record missing (drills, 2026-11-22, both mutations edited back). |
| none (Rust-only) | injected ports and checkpoint publication | `index_harness::injected_ports_use_the_real_tree_and_follow_checkpoint_publication` | Checks the injected local store and renderer factory during rebuild, the wrapper's identity in the harness, and a rebuild bind through that wrapper. The caller listener sees the saved checkpoint. The injected parser runs during rebuild and its count rises by exactly one before the create's history hook, during the URL-collision check. |
| none (Rust-only) | source order and store routing | `index_harness::explicit_sources_keep_registry_rank_and_primary_write_overrides_stay_rooted` | The fixture retains caller source order and every configured root's policy. The builder publishes in registry rank order, and an override diverts only the primary root's writes. |

## File-backed discussion fixture

The census assigns no Kotlin test declarations or witness gaps to the fixture. These Rust-only checks cover the wiring used by the downstream discussion tests.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | direct reparse of an external comment | `discussion_world::direct_reparse_publishes_an_external_comment_to_the_real_rows` | Writes a new comment on disk and verifies the real discussion row and entry are rebuilt. Skipping submission left the comment count at one instead of two. |
| none (Rust-only) | real writer and store seams | `discussion_world::writer_uses_fixed_page_bytes_ids_clock_and_real_store_hooks` | Starts discussions on both pages, reads the stored page anchor, checks independent comment and discussion sequences and the fixed clock, and observes actual entry scans and capped reads. |
| none (Rust-only) | row apply observer | `discussion_world::row_observer_records_only_successful_blocking_and_try_applies` | Checks both writer entry points hold the real lock, preserve the write arguments and record only successful SQLite writes. A busy writer skips the try path, and a SQLite trigger forces a typed apply failure. |
| none (Rust-only) | executor wiring and recovery | `discussion_world::executor_drives_its_override_store_and_recovery_hooks_with_manual_time` | Drives immediate and delayed checks on the alternate real store, then exercises the configured retry delay and both generation-clear callbacks. |
| none (Rust-only) | manual alarm drive | `discussion_world::manual_alarm_keeps_order_and_allows_a_callback_to_rearm` | Checks insertion order, delay selection, empty selection, rearming from callbacks and retained delay history. |
| none (Rust-only) | deterministic fixture teardown | `discussion_world::teardown_closes_the_database_and_clears_queued_work_before_removing_the_tree` | Retains adapter and executor handles across close, checks rejected reads and discarded alarms, and checks drop cleanup and isolation of a second private tree. |
| none (Rust-only) | store-identity read permit | `discussion_world::reparser_shares_the_full_read_permit_only_for_the_world_store` | Checks the reparser shares the full read permit for the default store and an explicit reference to the same store, and not for a distinct store instance. Inverting the identity check left three permit owners where four were expected. |

## Anchor precompute cache write failure

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| server/src/test/kotlin/com/plainbase/domain/service/AnchorPrecomputeTest.kt | a discussions db match cache write unsyncs its root | `index_precompute::a_discussions_db_match_cache_write_unsyncs_its_root` | A persistence failure at the blocking row writer marks the root unsynced, leaves the real cache empty and schedules only the initial zero-delay alarm. |
