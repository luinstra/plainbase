# Engineering rules

Read for code, architecture, dependency, storage and configuration work. The
[backend map](../backend-architecture.md) lists the Rust crates. Use source, tests and the
[ADRs](../decisions/README.md) to verify implementation boundaries.

## Content and state

- Ordinary Markdown/assets in configured local roots or object storage remain current-content
  authority. Agent reads return raw file Markdown, not rendered text or search-index artifacts.
- Page identity is rooted: `(RootName, PageId)`. Generate new page IDs through the UUIDv7 provider;
  retain the existing version-agnostic UUID reader. See [ADR-0012](../decisions/0012-per-root-page-identity.md).
- `plainbase.db` holds durable application state, including identity and recovery records. It is not
  disposable merely because page files are authoritative. `search.db` and `discussions.db` are derived
  indexes. Discussion files live under each enabled root's `.plainbase/discussions/`; see
  [ADR-0013](../decisions/0013-discussions-are-files-in-a-per-root-collection.md).
- A scan proves what it read, not that unread pages were deleted. Unwitnessed bindings require the
  existing absence-proof/freshness protocol, not percentages, empty-directory heuristics or watcher
  events alone. Preserve limbo and recovery records. Review `IndexBuilder.AbsencePass`, `AbsenceProof`
  and the retirement transaction together when changing deletion or publication.
- Safety/authority inputs get no implicit defaults. Require callers to supply evidence explicitly,
  especially where an empty witness set permits more deletion. Put these requirements in types and
  port signatures rather than relying on one caller to remember a filter; see `RetirementRepository.applyProofs`.
- File formats should tolerate unknown keys and unrelated files while validating known values.
  Rewriters preserve unknown content and unrelated bytes. Keep explicit security/format boundaries;
  do not silently broaden accepted syntax. See [OKF compatibility](../okf-documents.md).
- Server and offline commands default directly to `$HOME/.plainbase`. An explicit nonblank `DATA_DIR`
  wins, including relative paths and container `/data`. The common loader guards legacy launch-CWD
  `data` state; do not silently migrate, merge or relocate documents. Shared state does not change
  relative content-path semantics. Use absolute configured root paths across launch directories.
  See [ADR-0015](../decisions/0015-server-home-directory.md) and [configuration](../configuration.md).

## Database concurrency and resource bounds

- Identify the driver before making a concurrency claim. The Rust `BeginImmediateSqliteDriver` pools
  file-backed connections and uses one exclusive connection for an in-memory database. Exercise the
  file-backed driver to verify its concurrency behavior. Prefer one SQL statement for a hot read
  requiring one consistent snapshot.
- Every app-DB transaction uses `BEGIN IMMEDIATE`, including read-only bodies, and holds the write
  lock from BEGIN. Keep expensive non-DB work (hashing, file I/O, network) outside it while retaining
  necessary transactional checks. Audit callers and cleanup whenever a change moves where exceptions
  can occur. See [SQLite operations](../operating-plainbase.md) and the
  [driver](../../server-rs/crates/plainbase-store/src/sqldelight/begin_immediate_sqlite_driver.rs).
- Size memory bounds for the workload and concurrency. In object mode, measure cold hydration as
  well as serving against the deployment's memory limit. See
  [container trust and memory](../deploy/object-storage.md#container-trust-and-memory).

## Evolving contracts and reader addresses

- Pre-1.0 DTOs can evolve when the feature needs a better contract. Change server/client shapes and
  their goldens together, explain the change, and inspect actual consumers. Do not infer that there
  are no users from an old memory or treat a historical "frozen" label as the sole reason to reject
  a change. Preserve explicit published compatibility commitments, including the
  [versioned theme contract](../theming.md#compatibility).
- When a pre-1.0 namespace decision arises, propose useful reservations while they are cheap to remove;
  adding them later can refuse existing installations. Check actual registrations and refusal paths.
  Update test names/rationale with the behavior, not just booleans. See
  [reserved root segments](../../server-rs/crates/plainbase-domain/src/root/reserved_segments.rs).
- Reader addresses come from server-provided page/folder URLs. Match a folder URL verbatim after a
  by-path 404; never slugify or invent it client-side. An authored index/README replaces the generated
  listing, and its bare-page address canonicalizes to the folder. Preserve the current-address guard
  before redirects so an outgoing page cannot undo a newer navigation. See the amendments in
  [ADR-0003](../decisions/0003-folder-landing-pages.md) and `DocsPage`/`folderByUrl`.

## Dependencies and boundaries

- **Server dependencies default to no.** Give a reason for any Cargo addition.
- Use the Rust workspace's existing boundaries. Keep `plainbase-domain` free of framework adapters
  and preserve the shared guarded authorization boundaries used by REST and MCP. Rust uses bundled
  SQLite through `rusqlite`. Keep the durable application database separate from the derived search
  and discussion indexes, which rebuild from their sources.
- The frozen Kotlin server under `server/` retains its GraalVM native-image constraints. Netty,
  Jackson, Gson and Exposed are banned, including transitive resolution. Ktor uses CIO and
  serialization uses kotlinx.serialization. App state uses SQLDelight. Derived indexes use raw
  JDBC over the same xerial driver, with drop/recreate for schema changes. See
  [ADR-0004](../decisions/0004-raw-jdbc-for-derived-search-db.md).
- For a runtime-classpath change under `server/`, update `server/dependency-allowlist.txt` with
  `./gradlew :server:writeDependencyAllowlist` and include it with the catalog change. Keep
  `DomainPurityTest` and `ChokePointArchitectureTest` in force for that server.
- Future compute-heavy services such as embeddings/OCR belong outside this binary. Existing embedded
  FTS5 is part of the current design, not permission to add a large in-process compute stack.
- Extract pure decision logic where it clarifies ownership, without layering abstractions merely to
  satisfy a diagram. Use immutable snapshots/build-then-swap where appropriate; do not add speculative
  concurrency controls to single-owner code.

## Code style

- Match the cleanest nearby implementation and preserve domain-specific errors where the contract
  requires them. Use rustfmt and Clippy in the Rust workspace. Use tracing for operational logs and
  keep command results on stdout. The shared log level setting is `PLAINBASE_LOG_LEVEL`.
- For edits under `server/`, use idiomatic Kotlin and follow Kotlinter/ktlint and `.editorconfig`
  (140 columns). Use kotlin-logging for operational logs and reserve `println` for CLI output.
- Explain decisions and invariants in comments, not control flow. Avoid build-cycle labels and
  references that only make sense alongside gitignored plans. Give each non-obvious invariant one
  maintained explanation instead of repeating proof essays.
- Use the existing semantic CSS tokens for frontend changes; read [theming](../theming.md) before
  changing theme definitions or adding token values.
- For UI work, read the [v2 handoff](../design/handoff-v2/README.md) and its owner decisions before
  proposing alternatives. It already records typography, dark/light surfaces, editor preview, search,
  tree page-icon placement and the desktop scope of that design pass. Reopen them when the owner asks.
- Keep prose plain and direct. Use commas, parentheses or simple hyphens instead of em dashes.
