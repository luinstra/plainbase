# Ledger: domain/root

Kotlin paths are relative to the repository root. Rust paths are inside `server-rs/crates/plainbase-domain/src/`.

| Kotlin file | Kotlin test | Rust test | Reason |
| --- | --- | --- | --- |
| server/src/test/kotlin/com/plainbase/frameworks/ktor/FrontendBundleTest.kt | every live top-level route segment is reserved | deferred | uses `ServerTopLevel.segments` (ported as root/server_top_level.rs `SEGMENTS`), but also needs `RootName`, `ReservedSegments` and `SpaTopLevel`, which are outside this unit |
| server/src/test/kotlin/com/plainbase/frameworks/ktor/FrontendBundleTest.kt | every mounted constant top-level route segment matches the declared inventory in every auth mode | deferred | uses `ServerTopLevel.segments`, and also needs `FrontendBundle`, `SpaTopLevel` and the auth-mode routing inventory, which are outside this unit |

## Notes

- No Kotlin test names `ServerTopLevel` other than FrontendBundleTest.kt. `DiscussionPersistenceFailure` and `DiscussionWatchSink` are not in this package and are ledgered in `discussion.md`.
- Rust-only test: `root/server_top_level.rs` `segments_keep_the_kotlin_list_order`.
