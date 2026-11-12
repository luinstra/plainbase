# Ledger: domain/history

One row per Kotlin test under `server/src/test/kotlin/` or `server/src/nativeTest/kotlin/`, in any package, that exercises a
file of this unit. Kotlin paths are relative to `com/plainbase/`; Rust paths are inside `server-rs/crates/plainbase-domain/src/history/`.
Columns: Kotlin file, Kotlin test name, Rust test (or `deferred` or `not applicable`), reason.

`domain/history` has no test directory of its own. Both files are declarations: the only behavior in them is `HistoryChange.Put`'s
hand-written equality and the `headBlobs` and `blobId` defaults.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/DiscussionCommitTest.kt | put history changes compare byte content | `history_provider::tests::put_history_changes_compare_byte_content` | ported, same path and bytes (a second buffer with the same content, as `bytes.copyOf()`). Kotlin's `hashCode()` equality becomes equal hashes under one `RandomState` |
| frameworks/git/NoOpHistoryProviderTest.kt | no .git is created and every op is a no-op | deferred | its subject, `NoOpHistoryProvider`, is declared in `frameworks/git/NoOpHistoryProvider.kt`, outside this unit (the git adapter crate). It calls `commit` and `log` through Kotlin's default arguments, which are explicit `None` arguments in the Rust port |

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
