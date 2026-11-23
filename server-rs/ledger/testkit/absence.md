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
