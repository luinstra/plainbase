# Ledger for testkit/absence

These Rust-only checks exercise the AbsenceWorld fixture. The Kotlin suites that consume the fixture retain their existing ledger rows.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | restart retains durable state | `absence_world::restart_keeps_the_checkpoint_and_token_but_discards_observation_authority` | A watched rebuild publishes two checkpoint rows. Restart preserves both rows and the durable observation token, clears the open epoch, and leaves a missing page's binding intact through two scans by a fresh builder. It also checks that omitting the search indexer leaves FTS empty and rejects explicit search rebuild. Restarting into a fresh app database (drill, edited back) failed the checkpoint assertion with zero rows. |
| none (Rust-only) | watched delete with search | `absence_world::watched_delete_retires_the_binding_and_updates_checkpoint_and_supplied_search` | A watched delete retires the page's binding and removes its checkpoint and FTS rows. The same supplied indexer also rebuilds the two surviving pages. |
| none (Rust-only) | retained store detects replacement | `absence_world::retained_extra_store_reports_a_tree_swap_to_the_restarted_epoch` | A store created before restart sees a populated tree replacement and reports one identity rebind, which revokes the root's durable observation token, so the restarted epoch is no longer open. The original directory stays alive to prevent inode reuse from hiding the replacement. Moving away the replacement then exercises the vanished-root availability callback. |
