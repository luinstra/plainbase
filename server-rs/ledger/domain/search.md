# Ledger: plainbase-domain, package `search`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/` (JVM). Paths marked `native:` are under
`server/src/nativeTest/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/search/<file>.rs`, written as `<file>::<test>`.

Ported in this unit: `SearchQuery` (with `SearchResults`, `SearchHit`, `Highlight`), `PageDocuments` and
`SectionDocument`, the `SearchProvider` port with `PageSearchState`. No Kotlin test exercises these files alone, so
no Kotlin test is ported here. Three extra Rust tests have no Kotlin counterpart: `search_query::score_equality_follows_kotlin_double_compare`
pins the NaN and signed-zero rule that the Kotlin data-class `equals` applies to `SearchHit.score`,
`search_query::hit_equality_compares_every_field` pins that a difference in any other field (page id, root, heading id
set or absent, snippet, a highlight or the highlight list) makes two hits unequal, each pair checked against the compiled
Kotlin `SearchHit.equals`, and `search_query::search_query_keeps_int_edges_unclamped` pins that `limit`, `offset` and
`total` are not clamped.
`search_provider::port_is_object_safe_and_send_sync` is a compile-time check with no Kotlin counterpart.
`search_provider::rebuild_passes_a_producer_error_through_unchanged` runs an object-safe fake provider and checks that an
`Err` page item comes back as `RebuildError::Producer` with its message unchanged.

Row rule: a row exists for each Kotlin test whose subject is the `SearchProvider` port, its FTS5 adapter, or the
assertion reads a value of these types through that port (`SearchHit`, `Highlight`, `SearchResults`, `indexedState`,
`PageSearchState`). Every row is `deferred`: the adapter lives in plainbase-store, and the routes and CLI the consumer
rows need are not ported either. The "Reason" column is summarized from each test's name and the lines that name its
types; apart from the property-test row and the consumer rows, whose bodies were read, no body was read in full, so the
unit that ports a test reads the body first. Tests whose
subject is a consumer of the port (search service, indexer, index builder, write pipeline, routes, CLI, discussion
selection) are not in this file; see "Handed to owning units". The exceptions are the consumer tests at the end of the
table: each asserts a contract this file defines (UTF-16 highlight offsets, a finite score, the zero-hit pair) at the
wire, or compares hits with this file's equality. Em dashes in Kotlin test names are written as ` - `.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| test/search/SearchProviderContract.kt | indexing: every document field is searchable - title, heading, body, tags, aliases, owner | deferred | Abstract contract suite. Runs against the FTS5 adapter (plainbase-store), not ported. Asserts `SearchHit` values |
| test/search/SearchProviderContract.kt | indexing: a multi-token query demands every token (§A1 plain-text AND semantics) | deferred | Contract suite, as above. Asserts `SearchResults.hits` |
| test/search/SearchProviderContract.kt | citation payloads: a hit names the matched page and section; a page-level hit carries a null headingId | deferred | Contract suite, as above. Asserts `SearchHit.pageId`, `headingId` |
| test/search/SearchProviderContract.kt | citation payloads: finite descending scores, plain-text snippet, well-formed offsets (§A6 tier 3) | deferred | Contract suite, as above. Asserts `SearchHit.score`, `snippet`, `Highlight` |
| test/search/SearchProviderContract.kt | zero-hit behavior: an unmatched term and a token-free query both answer (0, []) - never an error | deferred | Contract suite, as above. Asserts `SearchResults.total` and `hits` |
| test/search/SearchProviderContract.kt | deletion: every document of a deleted page disappears and the engine forgets the page entirely | deferred | Contract suite, as above. Calls `SearchProvider.delete` |
| test/search/SearchProviderContract.kt | per-page replace semantics: a removed heading's document disappears with the replace | deferred | Contract suite, as above. Calls `SearchProvider.index` |
| test/search/SearchProviderContract.kt | rebuild semantics: full-corpus replacement - the old corpus is unfindable, indexedState mirrors the new corpus exactly | deferred | Contract suite, as above. Calls `rebuild` with a null retired set and asserts `indexedState` |
| test/search/SearchProviderContract.kt | filtering: port-level statusFilter - filtered out, included when listed, empty set matches nothing, null matches all | deferred | Contract suite, as above. Asserts `SearchQuery.statusFilter` semantics |
| test/search/SearchProviderContract.kt | indexedState truthfulness: empty engine, then index / per-page replace (hash + path) / delete are tracked exactly | deferred | Contract suite, as above. Asserts `PageSearchState` values |
| test/search/SearchProviderContract.kt | ordering is deterministic: the same query answers the same ordered hit sequence every time, ties included | deferred | Contract suite, as above. Asserts `SearchResults.hits` order |
| test/search/SearchProviderContract.kt | paging: limit/offset windows tile the full ordered result set; an empty window past the end keeps the true total | deferred | Contract suite, as above. Asserts `SearchResults.total` and `hits` |
| test/search/SearchProviderContract.kt | adversarial-query corpus: hostile inputs never error - every answer is shape-valid | deferred | Contract suite, as above. Asserts `SearchResults` shape |
| test/search/SearchProviderContract.kt | property: arbitrary adversarial strings never produce an engine error | deferred | Kotest property in the contract suite, `checkAll(200, adversarialQueries)` with no fixed seed. The generator (SearchProviderContract.kt:363-376) joins 0 to 16 pieces, each a code point in U+0020..U+10FFFF (surrogates mapped to U+FFFD), a lone surrogate U+D800..U+DFFF, or a fragment of the adversarial corpus plus whitespace and `deploy` variants. A lone surrogate is not a Rust `&str`, so the adapter port must decide how that piece is fed. Needs the adapter |
| test/search/SearchProviderContract.kt | criterion 6: concurrent searches during rebuilds never error and never see a torn (hit set, total) pair | deferred | Contract suite, as above. Concurrency; asserts `SearchResults` pairs |
| test/search/SearchProviderContract.kt | reopen durability: the indexed corpus survives an engine reopen - answers and indexedState intact | deferred | Contract suite, as above. Asserts `SearchResults` and `indexedState` after reopen |
| test/search/SearchProviderContract.kt | criterion 4: the fixed query set answers equivalently after a reindex and on a freshly built engine | deferred | Contract suite, as above. Asserts `SearchHit` equality through `ReindexEquivalence` |
| test/frameworks/search/Fts5SearchProviderContractTest.kt | (inherited) the 17 SearchProviderContract rows above, with a fresh database per test | deferred | Subclass with no test body of its own. Runs the contract against the FTS5 adapter |
| test/frameworks/search/Fts5SearchProviderContractTest.kt | (inherited) the 17 SearchProviderContract rows above, reopening the database on open | deferred | `Fts5ReopenedDbContractTest` subclass with no test body of its own. Same contract, reopened harness |
| test/frameworks/search/Fts5SearchProviderTest.kt | title matches show indexed body text and empty documents fall back within their own page | deferred | FTS5 adapter. Asserts `SearchHit` pageId and snippet |
| test/frameworks/search/Fts5SearchProviderTest.kt | fallback prefixes are bounded by Unicode code points and replace with the indexed generation | deferred | FTS5 adapter. Asserts `SearchHit.snippet` and `headingId` |
| test/frameworks/search/Fts5SearchProviderTest.kt | root filtering applies to count and windows in primary and trigram queries | deferred | FTS5 adapter. Asserts `SearchResults.total` and `SearchHit.root` |
| test/frameworks/search/Fts5SearchProviderTest.kt | every document field is searchable: title, heading, body, tags, aliases, owner | deferred | FTS5 adapter. Asserts `SearchHit` identity |
| test/frameworks/search/Fts5SearchProviderTest.kt | bm25 weights: a title hit outranks a page whose body repeats the term; scores are finite and descending (negated bm25) | deferred | FTS5 adapter. Asserts `SearchHit.score` order |
| test/frameworks/search/Fts5SearchProviderTest.kt | deterministic tiebreak: equal-score hits order by page_id then heading_id, stably across runs | deferred | FTS5 adapter. Asserts `SearchHit` order |
| test/frameworks/search/Fts5SearchProviderTest.kt | limit/offset page windows tile the full result set; total is window-independent | deferred | FTS5 adapter. Asserts `SearchResults.total` and `hits` |
| test/frameworks/search/Fts5SearchProviderTest.kt | statusFilter is port-level: filtered out, included when listed, empty set matches nothing, null matches all | deferred | FTS5 adapter. Asserts `SearchResults` under a status filter |
| test/frameworks/search/Fts5SearchProviderTest.kt | a query with no tokens (empty, whitespace, control characters) returns zero hits, never an error | deferred | FTS5 adapter. Asserts `SearchResults` total zero |
| test/frameworks/search/Fts5SearchProviderTest.kt | indexedState is engine truth: tracks index, per-page replace, and delete exactly | deferred | FTS5 adapter. Asserts `PageSearchState` values |
| test/frameworks/search/Fts5SearchProviderTest.kt | per-page replace semantics: a removed heading's document disappears with the replace | deferred | FTS5 adapter. Asserts `SearchHit` after `index` |
| test/frameworks/search/Fts5SearchProviderTest.kt | delete removes every document of the page from both indexes | deferred | FTS5 adapter. Asserts `SearchResults` after `delete` |
| test/frameworks/search/Fts5SearchProviderTest.kt | same id in two roots: both indexed, both searchable, multi-section intact | deferred | FTS5 adapter. Asserts `SearchHit.root` pairs |
| test/frameworks/search/Fts5SearchProviderTest.kt | rebuild retire of root A leaves root B (the carry exclusion is tuple-rooted) | deferred | FTS5 adapter. Asserts `SearchResults` after `rebuild` with a retired set |
| test/frameworks/search/Fts5SearchProviderTest.kt | a fresh cross-root row does not suppress the carry (the notSuperseded clause is tuple-rooted) | deferred | FTS5 adapter. Asserts `SearchResults` after `rebuild` |
| test/frameworks/search/Fts5SearchProviderTest.kt | equal-score cross-root hits order by root before page_id (deterministic tiebreak) | deferred | FTS5 adapter. Asserts `SearchHit.root` order |
| test/frameworks/search/Fts5SearchProviderTest.kt | A3 snippet contract: plain text (no sentinels), well-formed offsets that extract the matched term | deferred | FTS5 adapter. Asserts `SearchHit.snippet` and `Highlight` ranges (UTF-16) |
| test/frameworks/search/Fts5SearchProviderTest.kt | A3 surrogate-pair invariant: offsets over a non-BMP snippet always land on code-point boundaries | deferred | FTS5 adapter. Asserts `Highlight` offsets over a non-BMP snippet |
| test/frameworks/search/Fts5SearchProviderTest.kt | highlights may be empty when the engine matched a field the snippet does not show (legal, not an error) | deferred | FTS5 adapter. Asserts `SearchHit.highlights` is empty |
| test/frameworks/search/Fts5TrigramFallbackTest.kt | CJK rescue over the fixture corpus: ガイド finds the 日本語ガイド page | deferred | FTS5 adapter. Asserts `SearchHit.pageId` |
| test/frameworks/search/Fts5TrigramFallbackTest.kt | the fallback never fires when the primary MATCH has hits: substring-only matches stay invisible | deferred | FTS5 adapter. Asserts `SearchResults` |
| test/frameworks/search/Fts5TrigramFallbackTest.kt | zero primary hits fall back to substring semantics (non-CJK too), ranked by the trigram bm25 | deferred | FTS5 adapter. Asserts `SearchHit` order |
| test/frameworks/search/Fts5TrigramFallbackTest.kt | the fallback respects the same status filter and page window | deferred | FTS5 adapter. Asserts `SearchResults` under filter and window |
| test/frameworks/search/Fts5GenerationTest.kt | concurrent queries across generation swaps: never an error, never a torn (hits, total) pair; GC leaves one generation | deferred | FTS5 adapter. Concurrency; asserts `SearchResults` pairs |
| test/frameworks/search/Fts5GenerationTest.kt | per-page atomicity: a concurrent reader never sees a mixed old/new document set for one page | deferred | FTS5 adapter. Asserts `SearchHit` sets |
| test/frameworks/search/Fts5GenerationTest.kt | an aborted rebuild rolls back to nothing: queries keep the old corpus, the NEXT rebuild succeeds (no wedge) | deferred | FTS5 adapter. The producer's exception arrives as an `Err` page item and maps to `RebuildError::Producer`; the adapter must keep the old generation. Port the body's `IllegalStateException` expectation as that variant |
| test/frameworks/search/Fts5GenerationTest.kt | debris rows outside the active generation are swept at rebuild start (crash-shaped databases self-repair) | deferred | FTS5 adapter. Asserts `SearchResults` after `rebuild` |
| test/frameworks/search/Fts5GenerationTest.kt | an IN-PROGRESS rebuild never shifts live scores: uncommitted rows are invisible to FTS5's table-wide bm25 statistics | deferred | FTS5 adapter. Asserts `SearchHit.score` values |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | 600 rooted exclusions publish the expected carried and fresh corpus under a 999-variable writer limit | deferred | FTS5 adapter. Asserts `SearchResults` after `rebuild` with a captured set |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | all selected exclusion sizes preserve rooted carry, supersession, and primary/trigram search state | deferred | FTS5 adapter. Asserts `SearchResults` after `rebuild` |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | helper stages exact fixed-shape batches and clears every requested size | deferred | FTS5 adapter. Asserts the staged batch shape through `SearchResults` |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | null is unrestricted, empty carries, and a later explicit empty set does not reuse exclusions | deferred | FTS5 adapter. Distinguishes `None` (unrestricted) from `Some(empty)` in `rebuild`; the Rust type is `Option<IndexSet<RootedPageId>>` |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | a failed second population batch restores the sentinel and the same writer retries cleanly | deferred | FTS5 adapter. Asserts `SearchResults` after a failed `rebuild` |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | a publication failure after carry rolls back the old corpus and a different-set retry commits | deferred | FTS5 adapter. Asserts `SearchResults` after a failed `rebuild` |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | the first failed explicit rebuild rolls back TEMP creation and the next explicit rebuild recreates it | deferred | FTS5 adapter. Asserts `SearchResults` after `rebuild` |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | a reader during an explicit rebuild observes the complete old result until the commit | deferred | FTS5 adapter. Asserts `SearchResults` during `rebuild` |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | a reader transaction keeps its old WAL snapshot across the writer commit | deferred | FTS5 adapter. Asserts `SearchResults` across a commit |
| test/frameworks/search/Fts5RebuildExclusionTest.kt | TEMP exclusion state is writer-local, transient across reopen, and empty after publication | deferred | FTS5 adapter. Asserts `SearchResults` after reopen |
| test/frameworks/search/SearchDbTest.kt | self-healing: delete search.db (provider closed), reopen, sync repopulates fully from the snapshot | deferred | FTS5 adapter. Asserts `indexedState` after reopen |
| test/frameworks/search/SearchDbTest.kt | schema_version mismatch on open: every table is dropped and recreated, index state gone | deferred | FTS5 adapter. Asserts `indexedState` is empty |
| test/frameworks/search/SearchDbTest.kt | a matching schema_version on open preserves the index (no gratuitous drop) | deferred | FTS5 adapter. Asserts `indexedState` is kept |
| test/frameworks/search/SearchDbTest.kt | §4 hard rule: search.db is a separate file; deleting it never touches app state | deferred | FTS5 adapter. Asserts the file boundary through `SearchProvider` calls |
| test/frameworks/search/SearchEquivalenceTest.kt | criterion 4 variant A: delete search.db + reindex yields the same fixed-query-set sequences | deferred | FTS5 adapter. Asserts `SearchHit` sequences |
| test/frameworks/search/SearchEquivalenceTest.kt | criterion 4 variant B: delete search.db + self-healing sync alone yields the same sequences | deferred | FTS5 adapter. Asserts `SearchHit` sequences |
| test/frameworks/search/Bm25GoldenTest.kt | the golden set has the agreed coverage (~10-15 queries) | deferred | Reads `golden/search/bm25-queries.tsv` and asserts its row count. The rows are the queries the adapter answers, not a `SearchQuery` value |
| test/frameworks/search/Bm25GoldenTest.kt | top-1 for '$text' is $expectedPath#$expectedHeading (one dynamic test per golden row) | deferred | FTS5 adapter. Asserts `SearchHit.pageId` and `headingId` at rank one |
| test/frameworks/search/SnippetMarkersTest.kt | balanced sentinels become half-open UTF-16 ranges over the cleaned text | deferred | Asserts `Highlight` ranges from the snippet marker parser (adapter) |
| test/frameworks/search/SnippetMarkersTest.kt | R7 defensive: stray markers are stripped, unpaired ranges dropped, text intact | deferred | Asserts `Highlight` output of the marker parser |
| test/frameworks/search/SnippetMarkersTest.kt | a range end falling between surrogates snaps OUTWARD to the code-point boundary | deferred | Asserts `Highlight` end offsets across a surrogate pair |
| test/frameworks/search/SnippetMarkersTest.kt | a range start falling between surrogates snaps OUTWARD too | deferred | Asserts `Highlight` start offsets across a surrogate pair |
| test/frameworks/search/Fts5CorpusPerfTest.kt | 1,000-page corpus: build time + trigram delta recorded; warm query p95 < 200 ms (R14 policy) | deferred | Performance gate over `SearchResults`. Needs the adapter and a built corpus |
| native:frameworks/search/Fts5SearchProviderNativeTest.kt | body snippets and bounded Unicode fallback stay within the indexed root | deferred | Native image. FTS5 adapter; asserts `SearchHit` root and snippet |
| native:frameworks/search/Fts5SearchProviderNativeTest.kt | file db index, search, bm25 ordering, and snippet offsets work natively | deferred | Native image. FTS5 adapter; asserts `SearchHit` order and `Highlight` offsets |
| native:frameworks/search/Fts5RebuildExclusionNativeTest.kt | 600 rooted exclusions and null-empty distinction work in the native image | deferred | Native image. Asserts `rebuild` with `None` versus `Some(empty)` |
| native:frameworks/search/Fts5RebuildExclusionNativeTest.kt | metadata publication failure rolls back TEMP rows and different-set retries succeed natively | deferred | Native image. Asserts `SearchResults` after a failed `rebuild` |
| test/frameworks/ktor/SearchInvariantTest.kt | highlight offsets are well-formed per §A3, incl. the surrogate-boundary rule (non-BMP fixture) | deferred | Needs the search route and the FTS5 adapter. Asserts the `Highlight` contract this file defines (UTF-16 half-open ranges, ascending, never splitting a surrogate pair) at the wire, where `Highlight.toDto` copies the offsets unchanged (SearchDtos.kt:65); a byte-offset port fails it on the non-BMP fixture |
| test/frameworks/ktor/SearchInvariantTest.kt | scores are finite and non-increasing in hit order (§A4) | deferred | Needs the search route and the FTS5 adapter. Asserts the `SearchHit.score` contract (finite) and that it reaches the wire as a JSON number, not a string (hazard 14) |
| test/frameworks/ktor/SearchRouteShapeContract.kt | a hit response carries every frozen §A2 field with its frozen type, nullables present-null | deferred | Abstract route contract. Needs the route and an engine. Asserts each wire highlight lies within the snippet's UTF-16 length and the score is a finite JSON number |
| test/frameworks/ktor/SearchRouteShapeContract.kt | a zero-hit response keeps the identical top-level shape with an empty hits array | deferred | Abstract route contract. Asserts the `SearchResults` zero-hit pair (total 0, empty hits) at the wire |
| test/frameworks/ktor/Fts5SearchRouteShapeTest.kt | (inherited) the SearchRouteShapeContract rows above, with production route wiring | deferred | Subclass with no test body of its own. The contract's third test (an §A1 violation) is about `SearchService` validation, not these types |
| test/frameworks/cli/IndexDestroyRebuildDrillTest.kt | destroy search.db, recover via `plainbase reindex`: hashes, ordered answers, and the summary count all match | deferred | Needs the CLI reindex harness. Compares `indexedState` maps of `PageSearchState` before and after, and hit lists with `ReindexEquivalence.exactOrderedSequence`, which is `SearchHit` data-class equality (the hand-written `PartialEq` here, score by `Double.compare`), the same reason `SearchEquivalenceTest` has rows |
| test/frameworks/cli/LostDataDirRecoveryTest.kt | a lost DATA_DIR boots clean: fresh migrated DB, materialized id survives, fresh id minted, search answering | deferred | Needs the boot stack. Groups hits by `score` and compares sets of facets holding `List<Highlight>`, so it relies on this file's `Highlight` equality and score equality across two boots |

## Left out (not about these types)

- `test/search/SearchContractPurityTest.kt`, both tests (`the scan actually sees the contract package`, `the abstract contract suite is engine-blind`):
  source scans of the Kotlin contract package's imports. They assert on Kotlin source text, not on a value of these
  types. The Rust equivalent is the crate boundary in `Cargo.toml`: `plainbase-domain` has no engine dependency.
- `test/search/ReindexEquivalence.kt`: a helper (`QueryAnswer`, `Comparator`), not a test.
- `test/frameworks/search/MatchExpressionTest.kt`, six tests: the FTS5 `MATCH` expression builder. Assertions are on
  query strings; `SearchQuery` appears only as the input. Owned by the adapter unit (plainbase-store).
- `test/frameworks/search/SearchFixtures.kt`, `ContractFixtures.kt`: fixture builders, not tests.
- `test/frameworks/search/SearchDbConstructionTest.kt` (five tests) and `native:frameworks/search/SearchDbConstructionNativeTest.kt`
  (two tests): connection construction and cleanup in `SearchDb`. They name none of these types.

## Handed to owning units (not in this file)

Each file below references these types, but its assertions are about a consumer (search service, indexer, index
builder, write pipeline, retirement, routes, CLI, discussion selection, or wire DTOs). Its rows belong in the ledger of
the unit that ports that consumer. Per-test rows are not written here, so this list is the only record in this unit.

- `test/search/`: none beyond the rows above.
- `test/domain/service/`: every test file here that matched the type-name search. Among them: SearchServiceTest,
  SearchIndexerTest, SearchRetirementRecoveryTest, SearchRetirementTargetedTest, SearchRetirementBacklogTest,
  SearchRetirementReclaimConcurrencyTest, IndexBuilder*Test (about 20 files), WritePipeline*Test (about 8 files),
  IndexSnapshotAssemblerTest, IndexCollaboratorAuthorityTest, SectionSplitterPropertyTest, SectionSplitterGoldenTest,
  AbsenceAuthorityTest, AbsenceInterleavingHarnessTest, ObservationEpochConvergenceTest, GitAbsenceConvergenceTest,
  EpochMintRestoreRaceTest, WritePathCorpusPerfTest, MultiRootCorpusPerfTest, RootDeleteAuthorityTest, TreeBuilderTest.
  Helpers (`AbsenceWorld`, `IndexHarness`, `SearchRetirementWorld`, `ContentPolicyTestConstructors`) are not tests.
  This list is by grep and is not exhaustive per file: the owning unit reads each file when it ports the consumer.
  The rows for `SearchIndexerTest`, `SectionSplitterPropertyTest` and `SectionSplitterGoldenTest`, and for the consumer
  tests that call `sync`, `rebuild` or `sync_page`, are in the `SectionSplitter and SearchIndexer` section of `service.md`.
- `test/frameworks/ktor/`, `test/frameworks/mcp/`, `test/frameworks/cli/`, `test/frameworks/koin/`,
  `test/frameworks/runtime/`, `test/frameworks/lifecycle/`, `test/frameworks/objectstore/`,
  `test/frameworks/filesystem/`, `test/frameworks/git/`, `test/frameworks/config/`, `test/frameworks/sqldelight/`:
  REST, MCP, CLI, wiring and goldens that read search output. Owned by the route, CLI and wiring units. The
  exceptions with rows above are `SearchInvariantTest` (two of its four tests), `SearchRouteShapeContract` with
  `Fts5SearchRouteShapeTest`, `IndexDestroyRebuildDrillTest` and the first test of `LostDataDirRecoveryTest`.
  `WireTypeGoldenTest` builds `HighlightDto` literals, not `Highlight`, so it stays with the protocol unit.
- `test/acceptance/` (Phase1AcceptanceTest, Phase2AcceptanceTest, ForeverApiGoldenSuite) and
  `test/domain/discussion/SelectionResolverTest.kt`, `test/domain/page/PageIndexPerRootIdTest.kt`,
  `test/ServerRunOwnershipTest.kt`, `test/DomainPurityTest.kt`: consumers or whole-tree scans.
- `native:` consumers: `frameworks/search/SearchRetirementWiringNativeTest.kt`, `frameworks/cli/SearchRetirementLifecycleNativeTest.kt`,
  `frameworks/cli/ReindexCommandNativeTest.kt`, `frameworks/ktor/SearchRouteNativeTest.kt`,
  `frameworks/ktor/NativeRestWiring.kt`, `domain/service/IndexBuilderNativeTest.kt`,
  `domain/service/WritePipelineNativeTest.kt`, `domain/discussion/SelectionResolverNativeTest.kt`,
  `acceptance/Phase1AcceptanceNativeTest.kt`, `frameworks/cli/DesktopServeNativeTest.kt`,
  `frameworks/objectstore/ObjectMirrorReadAfterCompleteScanNativeTest.kt`, `ServerLifecycleLauncher.kt`.
