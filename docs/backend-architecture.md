# Backend architecture

Plainbase 0.8 serves from the Rust workspace in [`server-rs/`](../server-rs/). Its
[`Cargo.toml`](../server-rs/Cargo.toml) declares the crates under `crates/` as workspace members.

- `plainbase-cli` runs the server and offline commands and assembles their dependencies.
- `plainbase-config` loads environment and TOML settings and validates startup configuration.
- `plainbase-domain` defines models, service logic and ports.
- `plainbase-fs` handles local content, files, locks and watchers.
- `plainbase-fsevents` wraps the macOS FSEvents stream.
- `plainbase-git` runs system Git and manages history and disaster-recovery bundles.
- `plainbase-guard` provides the authorization-checked application facades.
- `plainbase-http` serves REST, Streamable HTTP MCP and the embedded web UI.
- `plainbase-lifecycle` coordinates resource ownership, scheduling and shutdown.
- `plainbase-markdown` reads frontmatter and renders Markdown.
- `plainbase-objectstore` provides the S3-compatible client, hydration and local mirror.
- `plainbase-protocol` defines request, result and error types and shared parsing.
- `plainbase-security` handles password and token primitives and proxy CSRF.
- `plainbase-store` implements SQLite persistence and the search and discussion indexes.
- `plainbase-sys` wraps low-level platform calls for process setup, output and allocator maintenance.
- `plainbase-testkit` provides shared fixtures and integration and conformance tests.

The Rust page index retains Markdown, headings and link outcomes. HTML renders on request from
the source and root view in the authorized snapshot. Search extracts sections from parse events
for changed pages during a full sync and for each page pulled during a search rebuild. On cold
startup, that means one full render per page for snapshot metadata and a second parse for search
that skips HTML generation and link resolution. Full sync writes changed pages in batches and
retries a failed multi-page batch one page at a time. A batch flushes when held bytes reach 512 KiB
or, even below that threshold, before adding a page if growing the batch's slot array would reach it.
A targeted page update reuses
the sections from its indexing render. The index also retains the original bytes of malformed
UTF-8 pages so rendering preserves byte ranges and replacement characters.

The Kotlin description below records the pre-0.8 server, the implementation that shipped in v0.7.0.
The description was last reviewed on 2026-09-18, before that release. Its source links point at commit
4e295244, which still has the Kotlin source.

## Authority and durable state

| State | Current authority and recovery boundary |
| --- | --- |
| Content bytes | Local configured root directories own Markdown/assets, or the object bucket owns them in object mode. `DATA_DIR/mirror` and `mirror-state` are derived object-mode caches. |
| Identity and application state | `DATA_DIR/plainbase.db` owns `id_map`, materialization, retirement history, aliases, users/tokens/sessions, roles, audit and proposal workflow. A materialized page ID also lives in frontmatter; an unmaterialized binding is DB-only and cannot be reconstructed with the same permalink after DB loss. Back up the content authority and this database; see [backup guidance](operating-plainbase.md#backups). |
| Search | `DATA_DIR/search.db` is raw-JDBC/FTS5 derived state and is deletable/rebuildable from the content tree; [ADR-0004](decisions/0004-raw-jdbc-for-derived-search-db.md) is the boundary. |
| Discussions | `DATA_DIR/discussions.db` is raw-JDBC derived state and is deletable/rebuildable at boot from `.plainbase/discussions/` in each discussion-enabled editable local root; those files are the source of truth. Disabled roots retain all authoritative files for backup and re-enable after restart, while rebuilds and discussion watchers exclude them. Object-mode, read-only and non-local roots do not support discussions. |
| Published reads | `IndexBuilder.current` is the atomically published immutable `PageIndex`. It is a serving snapshot, not a transaction spanning the app DB, search DB and content source. |
| History | Git and object-mode history bundles preserve optional commit history, which cannot be rebuilt from current content alone. They do not replace current content authority. See [Git ADR](decisions/0006-git-via-system-binary-not-jgit.md), [object-storage ADR](decisions/0010-object-storage-backend.md) and [operating guidance](operating-plainbase.md). |

The authority split is implemented by [`PageIdentityService::resolve`](../server-rs/crates/plainbase-domain/src/service/page_identity_service.rs),
the [`IdMapRepository`](../server-rs/crates/plainbase-domain/src/repository/id_map_repository.rs),
the [identity schema](../server-rs/crates/plainbase-store/sql/IdMap.sq),
[`SearchDb`](../server-rs/crates/plainbase-store/src/search/search_db.rs),
and [`ObjectContentStore`](../server-rs/crates/plainbase-objectstore/src/object_content_store.rs).
See [ADR-0012](decisions/0012-per-root-page-identity.md) for rooted identity and retirement guarantees.

## Composition and ownership

```text
CLI/config + root boot gates
        -> owned runtime/resource assembly
        -> one GuardedRead/Mutating/Proposal facade graph
        -> REST routes and MCP mount
        -> shared neutral protocol contracts
```

[`runOwnedServer`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/Application.kt) owns startup resources and lock lifetime.
[`buildGuardedApplication`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/ktor/GuardedApplicationFactory.kt) builds the one guarded graph;
[`RestModule`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/koin/RestModule.kt) owns its route-context registration. Shared
wire vocabulary is under `frameworks/protocol`; HTTP-only response/status/cookie behavior remains in `frameworks/ktor`, and
MCP session/SSE behavior remains in `frameworks/mcp`.
The configuration seam is documented in [configuration boundaries](design/configuration-boundaries.md) and the
[backend configuration compatibility report](reports/backend-config-compatibility.md).

The Kotlin runtime used a neutral protocol package. Eligible single-local-root CREATE confirmation
used one transaction. The measured 3,000-page workload improved by 71–74%. Full scans, rendering,
link repair and publication remained part of rebuilds. See the
[backend operating envelope](reports/backend-operating-envelope.md).

## Startup, recovery and shutdown

Startup proceeds in this order: configuration/filesystem gates; root availability/history preparation; the `DATA_DIR`
lock; app database and resource construction; object hydration/history restore; discussion boot reconciliation and strict
reparse; watcher setup; initial rebuild and
snapshot publication; dirty-page and applying-proposal reconciliation; then the shutdown hook immediately before the
server starts. The implementation and ordering comments are in [`Application.kt`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/Application.kt)
and [`GitBundleDr.kt`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/git/GitBundleDr.kt).

Reads use one published snapshot per gated page read: [`GuardedReadFacade`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/ktor/GuardedReadFacade.kt)
resolves and checks policy before passing that snapshot to [`PageService`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/domain/service/PageService.kt).
Writes, rebuild/publication and recovery remain serialized by their existing owners. The private
`IndexBuilder.AbsencePass` captures freshness before source evidence and mints only accepted absence proofs;
unwitnessed rows remain limbo rather than becoming deletion authority. A root outage, incomplete watcher coverage and
per-page limbo are separate states.

Shutdown closes admission and drains admitted work before watchers, schedulers, Git maintenance, disaster recovery, transport/database
resources and the `DATA_DIR` lock. [`ServerResourceOwner`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/lifecycle/ServerResourceOwner.kt)
uses [`CompletionWait`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/lifecycle/CompletionWait.kt) to wait through
interrupts. Forecast durations warn operators; they do not cap completion, so a stuck collaborator can leave shutdown
pending indefinitely. Production grace/default policy is unchanged; see the
[shutdown measurements and policy](reports/server-shutdown-and-git-measurements.md).

## Operating limits

- Object mode remains one instance per bucket; `DataDirLock` only excludes a shared local `DATA_DIR`. See [the deployment rule](deploy/object-storage.md#one-instance-per-bucket-the-v1-rule).
- Rebuilds/publication are serialized in [`IndexBuilder`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/domain/service/IndexBuilder.kt); `search.db` has one synchronized writer and bounded reader pool in [`SearchDb`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/search/SearchDb.kt).
- `discussions.db` has one synchronized writer and a bounded reader pool in [`DiscussionDb`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/discussion/DiscussionDb.kt); [`JdbcDiscussionRows`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/main/kotlin/com/plainbase/frameworks/discussion/JdbcDiscussionRows.kt) provides discussion-row operations over it.
- `/healthz` is unauthenticated liveness: `status` stays `ok` while per-root `available`, watcher `coverage` and `limbo` report different facts. Root unavailability is sticky until restart; watcher coverage can recover.
- Enforced roles are global: VIEWER reads, EDITOR also edits/creates, and ADMIN also approves/manages. Agent READ_ONLY maps to VIEWER; PROPOSE/COMMIT map to EDITOR and cannot approve. Token mode is re-read per guarded call. These are not page ACLs; `auth.mode=off` bypasses the role matrix, while root editability still gates writes. Public mode requires `auth.mode=off` but instead applies a read-only policy that allows every caller to read and refuses every mutation, and it leaves write, discussion and MCP routes unmounted.
- Search is embedded FTS5. Search engine totals/ranking/snippets can lag the current page snapshot; the 256-entry FTS rebuild batch bounds queued JDBC entries/flushes, not total retirement work or a cumulative SQLite-variable count. See [FTS5 operations](operating-plainbase.md#searchdb-and-discussionsdb-are-derived-state).
- Meilisearch, OCR and embeddings remain future/out-of-process proposals; current search is FTS5.

## REST and MCP ownership

Both transports use the same guarded facades and per-call policy. Shared successful DTO/result shapes are kept in the neutral
protocol package, but transport errors and session behavior remain intentionally distinct.

| Surface | REST | MCP |
| --- | --- | --- |
| Successful shared results | HTTP status/body/header contract | Tool result over the MCP session; successful shared JSON is characterized against REST where specified |
| Unknown read root | HTTP 404 with `page_not_found` after the read gate | `invalid_root` for the root-pin path |
| Ordinary failure | HTTP status and `internal_error`/HTTP envelopes | MCP `isError` and `internal`/`not_found` envelopes |
| Ambiguity | HTTP status plus candidate URLs | Candidate root arguments and `isError` |
| Proposal creation | Shared response structure; each insert mints a new proposal ID | Same structure; a separate insert naturally has a different ID |

Direct page writes remain REST-only under COMMIT-token policy. MCP page writes use proposals; PROPOSE and COMMIT
tokens can start discussions and add comments directly through the same guarded discussion facades as REST.

The detailed tool guide is [Connect your agent](connect-your-agent.md#parity-with-the-rest-api). The bounded current
characterization lives in [`McpSurfaceTest`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/test/kotlin/com/plainbase/frameworks/mcp/McpSurfaceTest.kt),
[`McpRootPinTest`](https://github.com/luinstra/plainbase/blob/4e2952448d7259ac38331ac48d7ffc8424ae20bd/server/src/test/kotlin/com/plainbase/frameworks/mcp/McpRootPinTest.kt), and the maintained
[contract ownership report](reports/backend-contract-ownership.md). No broader MCP modernization is implied here.

## Verification, artifacts and deferred policy

Before 0.8, the tag workflow required the universal JAR, all three GraalVM binaries and the image.
See [Verification](agents/verification.md) for the current gates and
[Release preparation](DEVELOPMENT.md#release-preparation) for the current artifacts.

The reviewed Kotlin revision and claim-level traces are recorded in the
[ownership report](reports/backend-contract-ownership.md).
