# Ledger: cli/lifecycle

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/koin/ContentModuleWiringTest.kt | offline object ownership clears before close and cannot close the same store twice | `offline_store_resources::tests::offline_object_ownership_clears_before_close_and_cannot_close_the_same_store_twice` | Ported over a real object store built by `RootStoreFactory`. `own_object` hands back the same `Arc`; the injected closer fails with a shared sentinel that `close` returns unwrapped (`Arc::ptr_eq`); the second `close` and the drop backstop close nothing, so the close count stays 1. |

`OfflineStoreResources` keeps Kotlin's single owned store as one `Option`: `close` returns the closer's failure and the
drop backstop closes a store an early return left owned, discarding its failure. In the JVM server a second `own_object` or
a failed close reached ReindexCommand's command catch (`ReindexCommand.kt:109-121`, log and exit 1); AdoptCommand has no
catch around its resource scopes, so there it escaped `main` uncaught, a stack trace and a nonzero exit. No Rust input
reaches either path today: the production closer returns `Ok(())` and each command owns one object store.
