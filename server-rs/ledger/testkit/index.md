# Ledger for testkit/index

The harness is a fixture, and these Rust-only checks exercise its wiring. The Kotlin tests that use the fixture retain their existing ledger rows.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | shared database lifetime | `index_harness::rebuild_and_write_share_persistent_bindings` | Checks file-backed bindings across rebuild, create and edit. The create hook sees the materialized binding and the write-ahead mark in the fixture database at commit time. Also checks rendered content, checkpoints, full and targeted FTS, journal clearance after create and edit, and explicit teardown. Splitting the pipeline's identity repository or its journal into a separate database made the create return `WrittenButUnindexed` with the corresponding record missing (drills, 2026-11-22, both mutations edited back). |
| none (Rust-only) | injected ports and checkpoint publication | `index_harness::injected_ports_use_the_real_tree_and_follow_checkpoint_publication` | Checks the injected local store and renderer factory during rebuild, the wrapper's identity in the harness, and a rebuild bind through that wrapper. The caller listener sees the saved checkpoint. The injected parser runs during rebuild and its count rises by exactly one before the create's history hook, during the URL-collision check. |
| none (Rust-only) | source order and store routing | `index_harness::explicit_sources_keep_registry_rank_and_primary_write_overrides_stay_rooted` | The fixture retains caller source order and every configured root's policy. The builder publishes in registry rank order, and an override diverts only the primary root's writes. |
