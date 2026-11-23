# Ledger for testkit/absence

These Rust-only checks exercise the AbsenceWorld fixture. The Kotlin suites that consume the fixture retain their existing ledger rows.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | restart retains durable state | `absence_world::restart_keeps_the_checkpoint_and_token_but_discards_observation_authority` | A watched rebuild publishes two checkpoint rows. Restart preserves both rows and the durable observation token, clears the open epoch, and leaves a missing page's binding intact through two scans by a fresh builder. It also checks that omitting the search indexer leaves FTS empty and rejects explicit search rebuild. Restarting into a fresh app database (drill, edited back) failed the checkpoint assertion with zero rows. |
| none (Rust-only) | watched delete with search | `absence_world::watched_delete_retires_the_binding_and_updates_checkpoint_and_supplied_search` | A watched delete retires the page's binding and removes its checkpoint and FTS rows. The same supplied indexer also rebuilds the two surviving pages. |
| none (Rust-only) | retained store detects replacement | `absence_world::retained_extra_store_reports_a_tree_swap_to_the_restarted_epoch` | A store created before restart sees a populated tree replacement and reports one identity rebind, which revokes the root's durable observation token, so the restarted epoch is no longer open. The original directory stays alive to prevent inode reuse from hiding the replacement. Moving away the replacement then exercises the vanished-root availability callback. |

## File-backed search retirement fixture

The following are Rust-only checks for the fixture. The census assigns no Kotlin test declaration or assertion gap to this partition. Consumer rows keep their existing dispositions.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | seeded corpus and explicit command topology | `search_retirement_world::seeded_corpus_indexes_under_both_roots` | The explicit config names docs before handbook and shares the fixture paths. The real builder, FTS provider and checkpoint repository see all five rooted page IDs, including both roots' victim pages. |
| none (Rust-only) | durable application metadata and root selection across reopen | `search_retirement_world::reopen_preserves_durable_app_and_search_state_and_can_narrow_to_docs` | A real observed delete creates a retirement and an independent dirty mark remains. Restart preserves the bindings, retirement rows, four checkpoints, dirty journal, observations, both binding epochs and existing FTS rows. The new builder scans only docs when narrowed. Both config and reopen refuse a selection missing docs. Redirecting reopen to a fresh app DB failed at the checkpoint assertion with zero of four rows. |
| none (Rust-only) | offline callback success and failure | `search_retirement_world::offline_callback_reopens_after_success_and_leaves_the_stores_closed_on_error` | Retained adapters refuse operations during the callback. A successful offline write is visible through the reconstructed graph and a callback error leaves the stores closed until explicit reopen. |
| none (Rust-only) | checkpoint, search, retirement listener order | `search_retirement_world::publication_finishes_checkpoint_then_search_then_records_retirements` | Observes listener completion order and the retirement set after real checkpoint and FTS writes remove an observed deleted page. |
| none (Rust-only) | scan recording and retirement query counts | `search_retirement_world::scan_log_and_retirement_reads_distinguish_full_and_targeted_work` | A full pass records both scan attempts in rank order and reads the whole retirement set once. Targeted anchor reindex uses the point query and records no scan. The writer counts five FTS pages and the provider's anchor row carries the updated content hash. |

## Search retirement fault injection

The census assigns no Kotlin test declaration or witness gap to these fault hooks. The Kotlin consumer declarations keep their deferred dispositions.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | counted search publication failure | `search_retirement_world::search_publication_fails_twice_then_delivers_the_retirement` | Two failures leave the retired FTS row stale, including across reopen, while the checkpoint and retirement listeners still run. The builder contains the search listener's error after publishing the snapshot. The next delivery removes the row. Disabling arming failed at the first failure count (zero instead of one). |
| none (Rust-only) | injected provider delete failure | `search_retirement_world::injected_delete_failure_leaves_fts_stale_until_the_next_rebuild` | The pre-delegate failure preserves the FTS row and its search hits while a real rebuild retires the identity. The builder contains the listener error, and the next publication removes the row and its hits. |
| none (Rust-only) | delegated SQLite delete failure | `search_retirement_world::delegated_sqlite_delete_failure_is_recorded_and_forwarded` | A real SQLite trigger aborts the delete and leaves the generation unchanged. The provider records the engine message and extended code and returns the original store error with its SQLite cause. A later delete succeeds after trigger removal. |
| none (Rust-only) | one-shot retirement point-query failure | `search_retirement_world::point_query_fails_once_without_a_whole_read_or_an_index_attempt` | Targeted reindex publishes the changed page before the point check, then returns the point error before attempting to index it. The retry updates FTS without a whole-set read. |
| none (Rust-only) | counted provider index failures and events | `search_retirement_world::provider_counts_failed_indexes_and_records_attempt_failure_and_success` | The world enables monitor event recording with `set_record_monitor_events`. Both failures reach the targeted caller before FTS mutates. The successful third attempt updates FTS. The test pins event order, remaining counts and the scope of the provider's observability reset. |
| none (Rust-only) | provider-entry rebuild gate | `search_retirement_world::rebuild_gate_holds_the_old_fts_generation_until_release` | The old generation stays readable while an explicit rebuild waits at the gate. Completion is signaled and recorded only after a successful swap. A SQLite trigger aborts the generation update and the test verifies the absence of both the completion signal and the completion event. A later ungated swap also records completion. |
| none (Rust-only) | one-shot renderer panic | `search_retirement_world::renderer_panics_once_at_the_default_trigger_then_builder_recovers` | Rendering is total in Rust, so the fixture injects a panic. The test catches it, checks the Kotlin message and failure count, and rebuilds successfully on the same builder. |
| none (Rust-only) | renderer path matching | `search_retirement_world::renderer_stays_armed_until_the_explicit_path_is_rendered` | Rendering unrelated paths succeeds and leaves the fault armed. Adding the explicit nested path triggers the panic with that relative path in its message. |

## Search retirement reclaimed-epoch fixture

The census assigns no Kotlin test declaration or witness gap to this fixture partition.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | accepted operator retirement | `search_retirement_world::operator_retirement_removes_the_exact_binding_without_deleting_the_file` | The real proof application removes the rooted live binding and its checkpoint, retains the exact path and materialization in the tombstone, leaves the source bytes and other root's binding intact, and returns a typed missing-binding error on a repeat request. |
| none (Rust-only) | stale-search victim setup | `search_retirement_world::retired_victim_setup_leaves_the_old_fts_row_but_excludes_the_victim_from_the_holder` | The fixture removes the source file, retires its binding, and publishes a holder without the victim. The one injected search delete failure preserves the original FTS rows. |
| none (Rust-only) | one-shot gate after the whole retirement read | `search_retirement_world::retirement_query_gate_parks_with_the_materialized_set_until_release` | A concurrent app-DB retirement commits while the search rebuild is parked with the original set. Release lets the captured result drive the first swap. The next rebuild is ungated and sees the new retirement. Disabling arming failed at the gate-entry assertion. The ten-second release timeout returns a `StoreError` carrying `SearchRetirementRaceError::QueryGateReleaseTimeout` as its typed cause. This test does not exercise the timeout. |
| none (Rust-only) | race observability reset | `search_retirement_world::race_observability_reset_clears_only_the_race_observations_and_index_faults` | Clears provider events, both retirement read counts, provider index calls and pending index failures, and delegated SQLite delete failures. Preserves monitor event recording, the injected delete count, the scan log, and publication observations. |
