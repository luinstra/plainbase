# Ledger: domain/history

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/`, in any package, that exercises a
file of this unit. Kotlin paths are relative to `com/plainbase/`; Rust paths are inside `server-rs/crates/plainbase-domain/src/history/`.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

`domain/history` has no test directory of its own. Both files are declarations: the only behavior in them is `HistoryChange.Put`'s
hand-written equality and the `headBlobs` and `blobId` defaults. `HistoryProviders` (declared in `frameworks/runtime/`, placed in
this module by the layout) is ported as `history/history_providers.rs`; its rows are in the section at the end.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/DiscussionCommitTest.kt | put history changes compare byte content | `history_provider::tests::put_history_changes_compare_byte_content` | ported, same path and bytes (a second buffer with the same content, as `bytes.copyOf()`). Kotlin's `hashCode()` equality becomes equal hashes under one `RandomState` |
| frameworks/git/NoOpHistoryProviderTest.kt | no .git is created and every op is a no-op | not applicable | its subject, `NoOpHistoryProvider`, is declared in `frameworks/git/NoOpHistoryProvider.kt`, outside this unit. It is ported in the git adapter crate as `plainbase-git` `no_op_history_provider::tests::no_git_is_created_and_every_op_is_a_no_op` (row in `ledger/git/git.md`), with `commit` and `log`'s Kotlin default arguments as explicit `None` arguments |

## Rust-only tests in this unit

No Kotlin counterpart. They pin the shapes that replace Kotlin subclassing and default methods:

- `history_provider::tests::a_command_failure_shows_its_message_and_keeps_the_adapter_failure_as_its_source`
- `history_provider::tests::a_change_answers_its_path_and_the_default_head_reads_are_unverifiable`

## Not enumerated

These files use the history types only as fixture values or test doubles for another subject (the git adapter, the write pipeline,
the discussion writer and boot, the index builder, the routes). Their tests belong to the unit that owns that subject.

- JVM, under `server/src/test/kotlin/com/plainbase/`: `frameworks/git/` (the other tests of DiscussionCommitTest, GitCliHistoryProviderTest,
  DiscussionWriterGitTest, GitTestHarness), `domain/service/` (WritePipelineTest, DiscussionWriterTest, IndexSourceReaderIssueBufferingTest,
  IndexCollaboratorAuthorityTest, AbsenceInterleavingHarnessTest, GitAbsenceConvergenceTest, IndexBuilderHistoryBatchTest, ProposalServiceTest),
  `frameworks/ktor/` (HistoryCitationTest, HistoryRoutesTest, MultiRootRuntimeTest), `frameworks/discussion/` (DiscussionBootTest,
  DiscussionReparseInterleavingTest), `frameworks/objectstore/` (ObjectBindingLatchTest, ObjectGitDisabledWarnTest),
  `frameworks/runtime/IndexRuntimeFactoryTest.kt`, `frameworks/sqldelight/AppDbMigrationTest.kt`, `frameworks/cli/LostDataDirRecoveryTest.kt`.
- Native, under `server/src/nativeTest/kotlin/com/plainbase/frameworks/git/`: GitAbsenceOracleNativeTest, DiscussionGitCommitNativeTest,
  GitObjectBootGateNativeTest, GitBundleDrNativeTest, GitForegroundSettingsNativeTest, GitHistoryReadNativeSmokeTest, GitNativeSmokeTest.

## HistoryProviders

`HistoryProviders` is ported as `history/history_providers.rs`. Its `get` returns a typed `MissingHistoryProvider` for an unregistered root
with the message from Kotlin's `requireNotNull`. Discussion boot records it as the root's unsynced cause. The Koin rows are not applicable: Koin is replaced by a single
composition root, which has no counterpart in this unit, and the Rust `primary()` is pinned below.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/koin/HistoryModuleRootModeTest.kt | main with `history = off` records NOTHING - even sitting in a real repository the legacy path would commit into | not applicable (Koin registration) | The round 5 `koin` ruling retires the container lookup. `history_providers::tests::primary_is_the_provider_registered_under_the_primary_root` pins lookup through the per-root map. `ledger/domain/root.md` records the passing selection and composed write-hook halves. |
| frameworks/koin/ContentModuleWiringTest.kt | prepared LOCAL store, history, and availability retain identity after Koin registration | plainbase-testkit `content_module_wiring::prepared_local_store_history_and_availability_retain_identity_after_koin_registration` | The composed primary store, history provider, and availability share their prepared `Arc`s. The history identity assertion failed when `provider()` allocated a fresh no-op adapter and passed when the selection retained its adapter (`evidence-comp-content/red-prepared-no-op-history-identity.log`, `evidence-comp-content/green-prepared-no-op-history-identity.log`). |
| frameworks/koin/IndexModuleWiringTest.kt | the serving projection keeps the observed graph shared and defers request-time root status | `index_module_wiring::the_serving_projection_keeps_the_observed_graph_shared_and_defers_request_time_root_status` | Partial, `mechanics`. The runtime owns its `HistoryProviders` map by value. The history module and serving projection return the same underlying `Arc` for the primary root. |
| RootWiringArchitectureTest.kt | RootStores and HistoryProviders have one runtime declaration and none in Koin | plainbase-testkit `root_wiring_architecture::root_stores_and_history_providers_have_one_runtime_declaration_and_none_in_koin` | Ported as a scan of the Rust production sources: one `struct HistoryProviders` (history/history_providers.rs) and one `struct RootStores` (root/root_stores.rs). Also a row in `ledger/testkit/architecture.md` |
| CliBootGateArchitectureTest.kt | RootCommand names no individual boot check and no boot wiring - it calls ONE function | `cli_boot_gate_architecture::root_command_names_no_individual_boot_check_and_no_boot_wiring_it_calls_one_function` | The production source scan bans naming `HistoryProviders` in `root_command.rs`. See `ledger/testkit/architecture.md` for the full scan. |

Left out: `frameworks/runtime/IndexRuntimeFactoryTest.kt` builds `HistoryProviders` as an input to `IndexRuntimeFactory.observed`,
and its assertions are on the forwarded sources. `frameworks/koin/DiscussionModuleTest.kt`, `nativeTest/frameworks/ktor/NativeRestWiring.kt`,
`nativeTest/frameworks/discussion/DiscussionConfigRestartNativeTest.kt`, `domain/service/IndexBuilderCheckpointTest.kt`,
`frameworks/ktor/GuardedApplicationFactoryTest.kt`, `frameworks/discussion/DiscussionBootTest.kt` (:748) and the helpers
`frameworks/ktor/RestHarness.kt`, `frameworks/ktor/MultiRootRestHarness.kt` and `frameworks/ktor/AuthRouteHarness.kt` construct it
as a fixture.

Rust-only test in this section (no Kotlin counterpart):
`history_providers::tests::primary_is_the_provider_registered_under_the_primary_root`.

## Rust-only panic regression

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | | history/history_providers.rs `unregistered_history_lookup_returns_error` | An unregistered root returns the typed lookup error and the original message. |

## Content and history composition

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/koin/ContentModuleWiringTest.kt | the production module set resolves ContentStore to LocalContentStore in LOCAL mode | plainbase-testkit `content_module_wiring::the_production_module_set_resolves_content_store_to_local_content_store_in_local_mode` | The primary content port aliases the concrete prepared LOCAL store and the history port resolves. |
| frameworks/koin/ContentModuleWiringTest.kt | storage.backend=object resolves ContentStore to the hybrid; HistoryProvider resolves WITHOUT constructing the dead contentDir LocalContentStore (the R9 boot trap this test guards) | plainbase-testkit `content_module_wiring::storage_backend_object_resolves_content_store_to_the_hybrid_history_provider_resolves_without_constructing_the_dead_content_dir_local_content_store_the_r9_boot_trap_this_test_guards` | The primary port aliases the real object store, the LOCAL opener is forbidden by the fixture, and unset `git.enabled` resolves disabled history. |
| frameworks/koin/ContentModuleWiringTest.kt | object mode + explicit git.enabled=true resolves a real GitCliHistoryProvider over the mirror whose gateCheck() PASSES when git is present (C5 BOUND decision 1 - replaces the C4 refusal) | plainbase-testkit `content_module_wiring::object_mode_explicit_git_enabled_true_resolves_a_real_git_cli_history_provider_over_the_mirror_whose_gate_check_passes_when_git_is_present_c5_bound_decision_1_replaces_the_c4_refusal` | The composed provider aliases the prepared real Git adapter, is enabled, and passes its gate before mirror setup. |
| frameworks/koin/ContentModuleWiringTest.kt | object history provider and bundle DR share the prepared locks and repo-write monitor | plainbase-testkit `content_module_wiring::object_history_provider_and_bundle_dr_share_the_prepared_locks` | The provider's repo-write monitor, both bundle DR mutexes and both registered mutexes are the prepared `Arc`s. |
| frameworks/koin/ContentModuleWiringTest.kt | an omitted required LOCAL extra fails by root instead of aliasing the primary | plainbase-testkit `content_module_wiring::an_omitted_required_local_extra_fails_by_root_instead_of_aliasing_the_primary` | The typed missing-store error names `root 'extra'`; only the Koin exception wrapper retires. |
| frameworks/koin/ContentModuleWiringTest.kt | an omitted required LOCAL primary fails with the named missing input | plainbase-testkit `content_module_wiring::an_omitted_required_local_primary_fails_with_the_named_missing_input` | The typed missing-store error chain contains `no prepared LOCAL store for root 'docs'`; only the Koin exception wrapper retires. |
| frameworks/koin/ContentModuleWiringTest.kt | object mode resolves the lazy DR bundle and the no-op write-history adapter through production wiring | plainbase-testkit `content_module_wiring::object_mode_resolves_the_lazy_dr_bundle_and_the_no_op_write_history_adapter_through_production_wiring` | Explicitly acquires the real DR over the object store and calls the composed hook on `wiring.md` with `content` and no identities, returning no SHA. |
| frameworks/koin/ContentModuleWiringTest.kt | object mode snapshots the real durable rows and binding epoch at the LIST boundary | deferred | Implemented as plainbase-testkit `content_module_wiring::object_mode_snapshots_the_real_durable_rows_and_binding_epoch_at_the_list_boundary`. Uses real SQLite journal and bindings plus two S3 LIST polls. Blocker: the executor sandbox denies the loopback bind, so the assertions still need an observed pass. Owner: comp-content coordinator. |
