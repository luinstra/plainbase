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
| frameworks/koin/HistoryModuleRootModeTest.kt | main with `history = off` records NOTHING - even sitting in a real repository the legacy path would commit into | not applicable | Reads `HistoryProviders.primary` out of the Koin graph. Koin registration has no Rust counterpart in this unit. The Rust `primary()` is pinned by `history_providers::tests::primary_is_the_provider_registered_under_the_primary_root`. The per-root selection the map is built from is pinned by plainbase-cli `root_history_selection::tests::main_with_history_off_records_nothing_even_sitting_in_a_real_repository_the_legacy_path_would_commit_into`; the test's commit half stays deferred in `ledger/domain/root.md` |
| frameworks/koin/ContentModuleWiringTest.kt | prepared LOCAL store, history, and availability retain identity after Koin registration | deferred | Asserts that the store, `HistoryProviders` and availability the composition serves are the prepared instances. Koin is dropped, but the property is not: the Rust counterpart is `Arc::ptr_eq` on what the composition root receives, guarding against building a second store. Deferred to the composition root (`CompositionRoot`, wave 8; allocation carry) |
| frameworks/koin/IndexModuleWiringTest.kt | the serving projection keeps the observed graph shared and defers request-time root status | not applicable | Asserts that the serving projection holds the `HistoryProviders` instance Koin returns. Koin registration has no Rust counterpart in this unit |
| RootWiringArchitectureTest.kt | RootStores and HistoryProviders have one runtime declaration and none in Koin | plainbase-testkit `root_wiring_architecture::root_stores_and_history_providers_have_one_runtime_declaration_and_none_in_koin` | Ported as a scan of the Rust production sources: one `struct HistoryProviders` (history/history_providers.rs) and one `struct RootStores` (root/root_stores.rs). Also a row in `ledger/testkit/architecture.md` |
| CliBootGateArchitectureTest.kt | RootCommand names no individual boot check and no boot wiring - it calls ONE function | not applicable | Source-text scan of `frameworks/cli/RootCommand.kt`. Its `"HistoryProviders("` entry is a banned-token string in that scan |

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
