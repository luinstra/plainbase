# Ledger: domain/discussion

Kotlin paths are relative to the repository root. Rust paths are inside `server-rs/crates/plainbase-domain/src/`.

| Kotlin file | Kotlin test | Rust test | Reason |
| --- | --- | --- | --- |
| server/src/test/kotlin/com/plainbase/domain/discussion/DiscussionIdsTest.kt | a canonical v7 id is accepted by both factories | discussion/discussion_ids.rs `a_canonical_v7_id_is_accepted_by_both_factories` | ported |
| server/src/test/kotlin/com/plainbase/domain/discussion/DiscussionIdsTest.kt | a parsed uppercase v7 is accepted and normalized | discussion/discussion_ids.rs `a_parsed_uppercase_v7_is_accepted_and_normalized` | ported |
| server/src/test/kotlin/com/plainbase/domain/discussion/DiscussionIdsTest.kt | non canonical text is rejected | discussion/discussion_ids.rs `non_canonical_text_is_rejected` | ported |
| server/src/test/kotlin/com/plainbase/domain/discussion/DiscussionIdsTest.kt | wrong version or variant is rejected by both factories | discussion/discussion_ids.rs `wrong_version_or_variant_is_rejected_by_both_factories` | ported; the Kotlin `shouldThrow<IllegalArgumentException>` becomes the `from_uuid` error variant and its exact message |
| server/src/test/kotlin/com/plainbase/domain/discussion/DiscussionIdsTest.kt | discussion and comment ids are distinct types | discussion/discussion_ids.rs `discussion_and_comment_ids_are_distinct_types` | ported in part. The Kotlin runtime assertion `shouldNotBe` across the two types is replaced, not ported: Rust rejects the cross-type comparison at compile time, so the inequality is a compile-time guarantee. The remaining runtime check is a downcast that pins only that a discussion id is not a comment id |
| server/src/test/kotlin/com/plainbase/domain/discussion/DiscussionIdsTest.kt | the provider mints distinct valid ids | service/uuid_v7_discussion_id_provider.rs `the_provider_mints_distinct_valid_ids` | ported with `UuidV7DiscussionIdProvider` in the history-ids unit; its row is in `ledger/domain/service.md` |
| server/src/nativeTest/kotlin/com/plainbase/domain/service/UuidV7DiscussionIdProviderNativeTest.kt | mints v7 ids with the RFC variant that parse back | service/uuid_v7_discussion_id_provider.rs `mints_v7_ids_with_the_rfc_variant_that_parse_back` | ported with `UuidV7DiscussionIdProvider` in the history-ids unit; its row is in `ledger/domain/service.md` |
| server/src/test/kotlin/com/plainbase/domain/service/AnchorPrecomputeTest.kt | a discussions db match cache write unsyncs its root | deferred | throws `DiscussionPersistenceFailure` (ported in discussion/discussion_persistence_failure.rs), but the test needs the precompute, `DiscussionRows`, `TestAlarm` and the world harness from `domain/service` and `frameworks` |
| server/src/nativeTest/kotlin/com/plainbase/frameworks/discussion/DiscussionDbNativeTest.kt | injectedTriggerFailureSurfacesAsPersistenceFailure | deferred | asserts that a write rejected by a SQLite trigger reaches the caller as `DiscussionPersistenceFailure` with its `SQLException` cause kept, but needs `DiscussionDb` and `JdbcDiscussionRows` from `frameworks/discussion`, outside this unit |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder moved into the collection appears and a deleted one disappears within 5 s | deferred | implements `DiscussionWatchSink` as a test double, but drives `DiscussionWatcher`, a filesystem component not in this unit |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder made with mkdir then written converges within 5 s | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | a folder copied marker first then comments later converges within 5 s | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | a recreated discussions folder is watched again before its scan | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | an in-place edit inside a folder converges within one rescan period | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | a rename out of the collection removes the row | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | twenty rounds of create comment and resolve stay fresh | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | a malformed file becomes unreadable | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt | incomplete is listed on the root and never on the page | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | routing table | deferred | asserts the output of `DiscussionRouting.route` (DiscussionWatcher.kt:37-45), which is not ported and not in this unit. It is listed because the collection branch accepts a child name only through `DiscussionId.of`. No sink is involved |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | a folder created deleted or renamed in the collection raises discussion changed | deferred | watcher test; `DiscussionWatchSink` is only the test double (`RecordingDiscussionSink`) and the watcher is not in this unit |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | nested dot plainbase reaches neither content nor the sink | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | the content watcher is unchanged and never hears the collection | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | a symlinked plainbase is never registered or followed | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | a discussion overflow rescans and never touches content | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | replacing the collection keeps only its current watch key | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | an attribute failure on one root keeps another root watched | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | a registration IOException on one root keeps another root watched | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | a foreign interrupt stops either worker branch and warns | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | the first registration pass signals each root once | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | the tick fires under event traffic and re-registers a replaced plainbase | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | a watcher that cannot start never fails content | deferred | same as above |
| server/src/test/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherTest.kt | two watches per scope root and none for other roots | deferred | same as above |
| server/src/nativeTest/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherNativeTest.kt | collectionEventsReachTheSinkAndNeverTheContentCallback | deferred | watcher test; `DiscussionWatchSink` is only the test double (`recordingSink`), and the test drives `DiscussionWatcher` and the content `FileWatcher`, neither in this unit |
| server/src/nativeTest/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherNativeTest.kt | folderCreateInTheCollectionRaisesDiscussionChanged | deferred | watcher test; `DiscussionWatchSink` is only the test double (`sink`) and the watcher is not in this unit |
| server/src/nativeTest/kotlin/com/plainbase/frameworks/filesystem/DiscussionWatcherNativeTest.kt | symlinkedCollectionIsNeverRegistered | deferred | same as above |

## Rust-only tests in this unit

These were added to pin the hand-written checks and have no Kotlin row:

- `discussion_ids.rs`: `text_forms_that_uuid_parse_accepts_are_rejected_before_parsing` (simple, braced and URN forms), `version_and_variant_are_read_at_utf16_indexes` (non-ASCII text measured and indexed in UTF-16 units), `require_error_message_matches_kotlin`.
- `discussion_persistence_failure.rs`: `keeps_the_fixed_message_and_the_cause`.
- `root/server_top_level.rs`: `segments_keep_the_kotlin_list_order`.

## Not enumerated

These files reference `DiscussionId` or `CommentId` only as fixture values, to test other components. Their tests belong to the unit that owns the component under test, so they are not listed here.

- JVM files under `server/src/test/kotlin/com/plainbase/`: `domain/discussion/` (RowDerivationTest, DiscussionCodecTest, DiscussionAssemblyTest, DiscussionCodecSeedGenerator), `domain/service/` (DiscussionWriterTest, DiscussionFullReadsTest, IndexBuilderReindexTargetedTest, DiscussionUnsyncedTest, DiscussionAnchorMatchesTest), `frameworks/discussion/` (DiscussionDbTest, DiscussionBootTest, DiscussionWorld, DiscussionReparseInterleavingTest, DiscussionTransportSeed, DiscussionReadsTest, DiscussionWireGoldenTest, DiscussionPageSupplierCacheTest, DiscussionReadPermitLifetimeTest, DiscussionCancellationTest, DiscussionHeapProbeTest), `frameworks/filesystem/LocalDiscussionStoreTest.kt`, `frameworks/git/DiscussionWriterGitTest.kt`, `frameworks/koin/` (DiscussionModuleTest, DiscussionConfigWiringTest), `frameworks/ktor/` (DiscussionRoutesTest, GuardedDiscussionFacadeTest), `frameworks/mcp/` (McpDiscussionTest, McpDiscussionFixture).
- Native files under `server/src/nativeTest/kotlin/com/plainbase/`: `domain/discussion/DiscussionCodecNativeTest.kt`, `frameworks/discussion/` (DiscussionProjectionNativeTest, DiscussionConfigRestartNativeTest), `frameworks/filesystem/LocalDiscussionStoreNativeTest.kt`.
- The tests of `AnchorPrecomputeTest.kt` and `DiscussionDbNativeTest.kt` that have no row above use the ids only as fixtures in the same way.
