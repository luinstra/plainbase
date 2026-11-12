# Ledger: plainbase-domain, package `model`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/` (JVM). Paths marked `native:` are under
`server/src/nativeTest/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/model/<file>.rs`, written as `<file>::<test>`.

Ported in this unit: `LinkOutcome` (with `BrokenReason`, and the flat `resolved_url` accessor), `PageLink`,
`WriteOutcome`, `IdentityIssue` (with `Kind`, whose `name()` is the stored text). Rows for its tests are at the end.

No Kotlin test exercises these files alone. Every test that asserts on their values also drives `WritePipeline`,
`LinkResolver`, `ApplyDisposition`, `ProposalService`, `IndexSnapshotAssembler`, the Markdown renderer or the link
gate, none of which is ported. So no Kotlin test is ported in this unit. Two extra Rust tests have no Kotlin
counterpart: `link_outcome::broken_reason_wire_values_are_the_frozen_strings` pins the frozen strings, and
`link_outcome::resolved_url_is_absent_only_for_broken` pins the accessor. `page_link.rs` has no test: no Kotlin test
or Rust test targets it alone.

Row rule: a test has a row when one of its assertions reads a value of these types, or its subject is the
classification of one of their cases, or it asserts a `BrokenReason` wire string that the renderer or a route copied
into its output (`data-pb-link-error` in HTML, `reason` in a JSON golden). A test where the type is only a stub, fixture or helper argument, and whose
assertions are about another subject, is listed under "Left out" below with the reason. Em dashes in Kotlin test
names are written as ` - `.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/ApplyDispositionTest.kt | Written -> Applied(reindexDeferred=false), carrying the commit | deferred | Needs `dispositionOf` (`domain/service/ApplyDisposition.kt`, not ported). Classifies a `WriteOutcome.Written` |
| domain/service/ApplyDispositionTest.kt | WrittenButUnindexed -> Applied(reindexDeferred=true, commit=null) | deferred | Needs `dispositionOf`, not ported. Classifies `WrittenButUnindexed` |
| domain/service/ApplyDispositionTest.kt | Conflict with currentHash != proposedHash -> Conflicted (real drift) | deferred | Needs `dispositionOf`, not ported. Classifies `Conflict` |
| domain/service/ApplyDispositionTest.kt | Conflict with currentHash == proposedHash -> Applied (idempotent-replay; keys on EXACT bytes) | deferred | Needs `dispositionOf`, not ported. Classifies `Conflict` |
| domain/service/ApplyDispositionTest.kt | Conflict with currentHash == null (page_deleted) -> Conflicted | deferred | Needs `dispositionOf`, not ported. Classifies `Conflict` |
| domain/service/ApplyDispositionTest.kt | Unreadable -> Failed('unreadable') - the EXACT stable string, a varying cause does NOT change the reason (no leak) | deferred | Needs `dispositionOf`, not ported. Classifies `Unreadable` |
| domain/service/ApplyDispositionTest.kt | UnsupportedEdit -> Failed('unsupported_edit: <field>') | deferred | Needs `dispositionOf`, not ported. Classifies `UnsupportedEdit` |
| domain/service/ApplyDispositionTest.kt | the three create-only variants map to a STABLE, no-interpolation create_* Failed reason (C1, REACHABLE) | deferred | Needs `dispositionOf`, not ported. Classifies `AlreadyExists`, `SlugConflict` and `InvalidLocation` |
| domain/service/IndexBuilderHistoryCoherenceTest.kt | after a save the published page snapshot's commit matches its content_hash epoch | deferred | Needs `WritePipeline` and the index builder, not ported. Asserts the save is `Written` through `shouldBeWritten()` |
| domain/service/IndexCollaboratorAuthorityTest.kt | snapshot assembler direct surface | not applicable | JVM reflection over `IndexSnapshotAssembler`'s constructor, fields and methods, plus a Kotlin source-token inventory of the same declaration. The expected values name `PageIndexView` as the renderer-factory parameter type; the subject is the assembler's surface. No Rust counterpart |
| domain/service/IndexCollaboratorAuthorityTest.kt | dependency public authority exposure | not applicable | Asserts through JVM reflection (`PageIndexView::class.java`) and the Kotlin source index that `PageIndexView`'s public API exposes no forbidden authority type. The Rust trait's signatures name only `TreePath`, `EntryKind`, `String` and `Vec<TreePath>`, so the property holds by inspection; the reflection has no Rust counterpart |
| domain/service/IndexCollaboratorAuthorityTest.kt | assembler materialized result graph | not applicable | A JVM reflection walk of the `PageIndex` field graph (`materializedDataGraphViolations`): every class it reaches, including `PageLink`, `LinkOutcome` and its nested variants, `BrokenReason` and `PageIndexView`, must be on a reviewed list and hold no lazy or authority-typed field. The Rust `LinkOutcome`, `PageLink` and `BrokenReason` hold only `TreePath`, `String` and each other, so the property holds by inspection; the reflection has no Rust counterpart |
| domain/service/IndexSnapshotAssemblerTest.kt | should render each root from its URL-complete view and copy the single render result | deferred | Needs `IndexSnapshotAssembler` and the Markdown renderer, not ported. Asserts `LinkOutcome.Resolved.Page` on `links`, and `pageUrl` through the view |
| domain/service/LinkResolutionGoldenTest.kt | ordinary mmd links browse while image mmd links fetch guarded source bytes | deferred | Needs `LinkResolver`, not ported. Asserts `LinkOutcome.Resolved.Asset` and `External` classes |
| domain/service/LinkResolutionGoldenTest.kt | row $rowNo: "$link" -> $expectedOutcome ${expectedUrlOrHint...} (one dynamic test per row of `golden/link-resolution.tsv`, 34 rows) | deferred | Needs `LinkResolver`, not ported. `assertOutcome` checks each row's `LinkOutcome` class, `BrokenReason` wire value and URL |
| domain/service/MultiRootCorpusPerfTest.kt | 1,000 pages in 1 root vs 3: rebuild / create / render (ratios recorded, the 1-root literals gated) | deferred | Needs `WritePipeline` and the index, not ported. Asserts `WriteOutcome.Written` on create and save |
| domain/service/ProposalServiceTest.kt | apply: Written -> Applied; the row is APPLIED with the commit | deferred | Needs `ProposalService`, not ported. Its `FakeWriter` returns `WriteOutcome.Written` and the test checks the mapping |
| domain/service/ProposalServiceTest.kt | apply: WrittenButUnindexed -> Applied + reindexDeferred; applied_commit null + status_reason reindex_deferred | deferred | Needs `ProposalService`, not ported. Mapping of `WrittenButUnindexed` |
| domain/service/ProposalServiceTest.kt | apply: Conflict (drift) -> Conflicted (rebasable) | deferred | Needs `ProposalService`, not ported. Mapping of `Conflict` |
| domain/service/ProposalServiceTest.kt | apply: idempotent-replay Conflict (currentHash == hash(proposed)) -> Applied, not Conflicted | deferred | Needs `ProposalService`, not ported. Mapping of an equal-hash `Conflict` |
| domain/service/ProposalServiceTest.kt | apply: Unreadable -> Failed with the STABLE status_reason 'unreadable' (no raw cause) | deferred | Needs `ProposalService`, not ported. Mapping of `Unreadable` |
| domain/service/ProposalServiceTest.kt | apply: UnsupportedEdit -> Failed | deferred | Needs `ProposalService`, not ported. Mapping of `UnsupportedEdit` |
| domain/service/ProposalServiceTest.kt | apply of a CREATE claims APPLYING + drives the writer; each create-reachable WriteOutcome maps to its terminal | deferred | Needs `ProposalService`, not ported. Enumerates the create-reachable `WriteOutcome` cases and their terminal states |
| domain/service/SchemeAllowlistPropertyTest.kt | any scheme not on the allowlist resolves to blocked_scheme | deferred | Needs `LinkResolver`, not ported. Kotest property; the proptest port needs the generator and seed read from the source |
| domain/service/SchemeAllowlistPropertyTest.kt | allowed schemes always pass through as external, in any letter casing | deferred | Needs `LinkResolver`, not ported. Kotest property, as above |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | same-path create waits behind a gated old explicit swap and then indexes successfully | deferred | Needs `WritePipeline`, the search index and gated threads, not ported. Asserts `WriteOutcome.Written` |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | a creator reclaim before whole-set capture leaves the retained old row until creator publication | deferred | Needs `WritePipeline` and the search index, not ported. Asserts `WriteOutcome.Written` equality |
| domain/service/SearchRetirementReclaimConcurrencyTest.kt | a post-capture creator fails both index attempts and dirty reconciliation restores the reclaimed page | deferred | Needs `WritePipeline` and the search index, not ported. Asserts `WriteOutcome.WrittenButUnindexed` |
| domain/service/SearchRetirementTargetedTest.kt | a stale authorized edit remains dirty until same-path reclaim, then reconciles | deferred | Needs `WritePipeline` and the search index, not ported. Asserts `WrittenButUnindexed` |
| domain/service/SearchRetirementTargetedTest.kt | a live targeted write surfaces a point-authority failure and recovers without a whole read | deferred | Needs `WritePipeline`, not ported. Asserts `WrittenButUnindexed` |
| domain/service/SearchRetirementTargetedTest.kt | a proof from the post-CAS hook clears the dirty row and targeted refusal does not recreate it | deferred | Needs `WritePipeline`, not ported. Asserts `WrittenButUnindexed` |
| domain/service/WritePathCorpusPerfTest.kt | write-path ceilings: create/solo-save/blocked-save at 1,000 pages + the 250-page slope (recorded, tripwired) | deferred | Needs `WritePipeline` and the index, not ported. Performance gate; asserts `WriteOutcome.Written` |
| domain/service/WritePathCorpusPerfTest.kt | serve-shape create: full passes at the scan chokepoint - binding LOCAL observation, never a CI gate | deferred | Needs `WritePipeline` and the index, not ported. Performance gate; asserts `WriteOutcome.Written` |
| domain/service/WritePipelineConcurrencyTest.kt | concurrent saves to two different pages both succeed and write verbatim | deferred | Needs `WritePipeline`, not ported. Asserts `WriteOutcome.Written` on both saves |
| domain/service/WritePipelineConcurrencyTest.kt | two threads racing the same page with the same stale base_hash leave exactly one winner | deferred | Needs `WritePipeline`, not ported. Asserts one `Written` and one `Conflict` with `reason` `content_changed` |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | a watcher rebuild racing a create publishes a stale-but-consistent view; the create's rebuild converges | deferred | Needs `WritePipeline` and the index, not ported. Asserts `WriteOutcome.Written` |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE rebuild repairs an incoming broken link and fires its coordination scan | deferred | Needs `WritePipeline` and the index, not ported. Asserts `WriteOutcome.Written` |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE confirms bindings after an external content change | deferred | Needs `WritePipeline`, not ported. Asserts `WriteOutcome.Written` |
| domain/service/WritePipelineCreateRebuildRaceTest.kt | materialized CREATE falls back to ordered binds after an external ID change | deferred | Needs `WritePipeline`, not ported. Asserts `WriteOutcome.Written` |
| domain/service/WritePipelineCrossRootReindexTest.kt | a second root starting to hold the id mid-save must NOT send the reindex at the other root's file | deferred | Needs `WritePipeline` and the multi-root index, not ported. Asserts `WriteOutcome.Written` |
| domain/service/WritePipelineCrossRootReindexTest.kt | a second root starting to hold the id mid-save must NOT let a rename slip past the edit-classification guard | deferred | Needs `WritePipeline`, not ported. Asserts `WriteOutcome.UnsupportedEdit` with `field` `slug` |
| domain/service/WritePipelineLockOrderingTest.kt | a watcher rebuild racing a save cannot deadlock, and the save re-syncs search | deferred | Needs `WritePipeline` and the lock model, not ported. Asserts `WriteOutcome.Written` |
| domain/service/WritePipelineReconcileTest.kt | a post-write failure yields WrittenButUnindexed, with the bytes on disk and a write-ahead mark | deferred | Needs `WritePipeline`, the dirty journal and reconciliation, not ported. Asserts `WrittenButUnindexed` |
| domain/service/WritePipelineReconcileTest.kt | a no-write conflict after a prior WrittenButUnindexed restores the prior dirty row intact | deferred | Needs `WritePipeline`, not ported. Asserts `WrittenButUnindexed`, then `Conflict` with `reason` `content_changed` |
| domain/service/WritePipelineTest.kt | an external on-disk edit before reindex is never clobbered (disk-authoritative) | deferred | Needs `WritePipeline`, not ported. Asserts `Conflict` with `reason` `content_changed` |
| domain/service/WritePipelineTest.kt | a matching base_hash writes bytes verbatim and reflects in the snapshot | deferred | Needs `WritePipeline`, not ported. Asserts `Written` |
| domain/service/WritePipelineTest.kt | a slug change is rejected; a redirect_from change is rejected; an id change is rejected | deferred | Needs `WritePipeline`, not ported. Asserts `UnsupportedEdit` with `field` `slug`, `redirect_from` and `id` |
| domain/service/WritePipelineTest.kt | removing a materialized id is rejected; changing it is rejected; the file is untouched | deferred | Needs `WritePipeline`, not ported. Asserts `UnsupportedEdit` with `field` `id` |
| domain/service/WritePipelineTest.kt | a body-only edit to a page whose on-disk id differs from its assigned pageId is allowed | deferred | Needs `WritePipeline`, not ported. Asserts `Written` |
| domain/service/WritePipelineTest.kt | an unreadable on-disk file yields a typed Unreadable, not a throw | deferred | Needs `WritePipeline` and the content store, not ported. Asserts `Unreadable` with `cause` |
| domain/service/WritePipelineTest.kt | a mutated-target Unreadable retains the dirty mark; reconcile drift-skips a partial and clears a fully-landed copy | deferred | Needs `WritePipeline` and reconciliation, not ported. Asserts `Unreadable` |
| domain/service/WritePipelineTest.kt | a mutated-target create Unreadable retains the dirty mark; a nothing-landed one clears it | deferred | Needs `WritePipeline`, not ported. Asserts `Unreadable` on create |
| domain/service/WritePipelineTest.kt | a create whose search sync fails is WrittenButUnindexed; the dirty row is retained and reconcile recovers it | deferred | Needs `WritePipeline`, not ported. Asserts `WrittenButUnindexed` |
| domain/service/WritePipelineTest.kt | create threads author/committer through to the history hook | deferred | Needs `WritePipeline` and the history hook, not ported. Asserts `Written` |
| domain/service/WritePipelineTest.kt | only an eligible CREATE uses unchanged confirmation; ordinary rebuild stays on bind path | deferred | Needs `WritePipeline`, not ported. Asserts `Written` |
| domain/service/WritePipelineTest.kt | a CREATE confirmation failure retains bytes, dirty recovery, and the old published snapshot | deferred | Needs `WritePipeline`, not ported. Asserts `WrittenButUnindexed` |
| domain/service/WritePipelineTest.kt | a declined CREATE confirmation falls back to the original ordered binds | deferred | Needs `WritePipeline`, not ported. Asserts `Written` |
| frameworks/git/DiscussionWriterGitTest.kt | a page save cannot land inside a discussion commit | deferred | Needs `WritePipeline` and the git discussion writer, not ported. Asserts `Written` |
| frameworks/git/DiscussionWriterGitTest.kt | concurrent page saves and discussion comments all commit | deferred | Needs `WritePipeline` and the git discussion writer, not ported. Asserts ten `Written` results and no other outcome |
| frameworks/ktor/FacadeGuardTest.kt | save(editor) mints the grant and writes; save(viewer) throws and never reaches the mutator | deferred | Needs the guarded facade (`frameworks/ktor`, not ported). Asserts `WriteOutcome.Written` |
| frameworks/ktor/ProposalApplyAuthzRouteTest.kt | Unreadable -> Failed + status_reason 'unreadable', no FS leak (fake MutatingFacade at the facade boundary) | deferred | Needs the proposal apply route and `ProposalService`, not ported. Maps `Unreadable` to a failed status |
| frameworks/ktor/ProposalContentPolicyTest.kt | new proposals outside configured scope are rejected without persistence | deferred | Needs the guarded proposal facade and `WritePipeline`, not ported. Asserts `WriteOutcome.InvalidLocation` |
| frameworks/ktor/ProposalContentPolicyTest.kt | standalone Mermaid files are refused by both proposal and direct create guards | deferred | Needs the guarded facades, not ported. Asserts `WriteOutcome.InvalidLocation` |
| frameworks/ktor/ReadGoldenTest.kt | validate-links-broken.json - the PINNED 2-unresolved + 1-broken-anchor gate (master §2.6 acceptance 3) | deferred | Needs the validate-links route and the link checker, not ported. Compares the response to `golden/rest/validate-links-broken.json`, whose `reason` values `broken_missing` and `blocked_scheme` are `BrokenReason` wire strings |
| frameworks/markdown/CalloutsTaskListsTest.kt | preserves headings, links, nested callouts, and blocked-link behavior in one AST | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"`, the `BrokenReason` wire string, in the rendered HTML |
| frameworks/markdown/CalloutsTaskListsTest.kt | keeps duplicate heading ids, body text, references, and hostile HTML exact across callout containers | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | deferred | Needs the Markdown renderer, not ported. Asserts the rendered `data-pb-link-error` is `broken_missing` |
| frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass (one dynamic test per renderable row of `golden/link-resolution.tsv`) | deferred | Needs the Markdown renderer and `LinkResolver`, not ported. For a broken row, asserts the rendered `data-pb-link-error` equals the golden's `BrokenReason` wire value |
| frameworks/markdown/SanitizationTest.kt | javascript: link renders inert (blocked_scheme, no href) | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/SanitizationTest.kt | data: link renders inert (blocked_scheme, no href) | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/SanitizationTest.kt | ftp: link renders inert - allowlist, not blocklist (a non-dangerous scheme is still blocked) | deferred | Needs the Markdown renderer, not ported. Asserts the rendered `links` list (`List<PageLink>`) has one entry and `data-pb-link-error="blocked_scheme"` in the HTML |
| frameworks/markdown/SanitizationTest.kt | core autolink <javascript:…> is routed through the allowlist and rendered inert | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/SanitizationTest.kt | reference-style javascript: link renders inert (no live href) | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/SanitizationTest.kt | reference-style data: link renders inert (no live href) | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/SanitizationTest.kt | reference-style image with javascript: target renders inert (no live src) | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/SanitizationTest.kt | inline Markdown image with javascript: target drops src (inert) | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/markdown/SanitizationTest.kt | undefined reference `[TODO]` is literal text, not a routed (broken) link | deferred | Needs the Markdown renderer, not ported. Asserts the rendered `links` list (`List<PageLink>`) is empty |
| frameworks/markdown/SourceRangesTest.kt | fragment rendering escapes HTML and keeps link rewriting | deferred | Needs the Markdown renderer, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| frameworks/spike/ContractSmokeSpikeTest.kt | LINK spike row $rowNo: "$link" -> $expectedClass (one dynamic test per row of `golden/link-resolution.tsv`) | deferred | Needs `LinkResolver`, not ported. `assertLink` checks each row's `LinkOutcome` variant and `BrokenReason` |
| acceptance/Phase1AcceptanceTest.kt | link gate: zero broken links across the fixture tree EXCEPT the pinned manifest set | deferred | Needs the link checker and the index, not ported. Reads `BrokenReason.wireValue` of each reported broken link |
| native: domain/service/WritePipelineNativeTest.kt | a matching-hash save writes bytes verbatim and reports Written | deferred | Needs `WritePipeline` in the native image, not ported. Asserts `WriteOutcome.Written` and `newHash` |
| native: frameworks/markdown/CalloutsTaskListsNativeTest.kt | native renderer handles callout task list and blocked link | deferred | Needs the Markdown renderer in the native image, not ported. Asserts `data-pb-link-error="blocked_scheme"` in the rendered HTML |
| native: frameworks/ktor/ProposalDtoNativeTest.kt | the P1b apply-decision core + apply-rebase DTOs are native-proven (dispositionOf + reflection-free round-trip) | deferred | Needs `dispositionOf` and the proposal DTOs, not ported. Classifies `Written`, `Conflict` and `AlreadyExists` |
| native: frameworks/search/SearchRetirementWiringNativeTest.kt | after-capture reclaim waits for old swap then publishes through real create in-image | deferred | Needs `WritePipeline` and the search index, not ported. Asserts `WriteOutcome.Written` equality |
| native: acceptance/Phase1AcceptanceNativeTest.kt | link gate inside the image - zero broken links except the pinned manifest set | deferred | Needs the link checker and the index, not ported. Reads `BrokenReason.wireValue` of each reported broken link |

## Left out

Each test below names one of these types only as a stub, fixture or helper argument, or as KDoc or an import, and
its assertions are about another subject. None has a row.

- `domain/service/IndexBuilderFixtureTest.kt`: "one pass: each file read once, frontmatter values parsed once, and each page rendered once" (a counting renderer factory over `PageIndexView`).
- `domain/service/IndexBuilderReindexTargetedTest.kt`: "a failing search sync never loses the page precompute" (a counting renderer over `PageIndexView`).
- `domain/service/IndexPublicationStateTest.kt`: "should propagate required singular observation failure and recover on retry" (a renderer factory over `PageIndexView`).
- `domain/service/IndexSnapshotAssemblerTest.kt`: "should carry every skipped root page instance while publishing the readable root" (a renderer factory, and `pageUrl` used as a root probe; asserts publication).
- `domain/service/LinkResolutionGoldenTest.kt`: "the golden corpus is fully transcribed (34 rows)" (counts the TSV rows).
- `domain/service/LinkCheckerRootedAnchorTest.kt`: "a same-page anchor is validated per root: the same id in another root never shadows a broken anchor" and "both roots resolve their own anchor -> nothing broken (the control)" (a `PageLink` fixture passed to the link checker; assertions are on the checker's broken-anchor report).
- `domain/service/ProposalServiceTest.kt`: "reject of a PENDING returns Rejected; a second reject is NotPending; an unknown id is NotFound"; "apply: a double-claim loser returns NotPending and the writer is NEVER invoked"; "apply of an unknown id -> NotFound; of a non-PENDING row -> NotPending"; "apply: a thrown write AFTER the bytes landed rethrows AND stamps APPLIED (recovered), not stuck APPLYING"; "rebase of a CONFLICTED edit re-pins base+diff over the intervening bytes; proposed_content unchanged; status PENDING"; "rebase against an UNVERIFIED absence throws 503 - it does NOT stamp the row terminally rebase_target_gone"; "rebase whose pathOf returns null -> Gone AND the row is FAILED with status_reason rebase_target_gone"; "rebase Gone RACE: a lost failConflicted CAS (a concurrent transition won the row) returns NotConflicted, not Gone" (a `WriteOutcome` fake returns a value the test does not classify; assertions are on proposal status).
- `domain/service/FixtureIndexStub.kt`, `domain/service/IndexHarness.kt`: helper files, not tests.
- `frameworks/ktor/WriteRouteTest.kt`, `acceptance/ForeverApiGoldenSuite.kt`: the type appears only in KDoc; no test body names it. The suite's "PB-READ-2: validate_links (broken + clean) + get_page_metadata wire shapes are frozen (3 cases)" only re-runs `ReadGoldenTest`, whose validate-links case has its own row.
- `frameworks/markdown/SelectionResolverRenderedTest.kt`, `native: frameworks/markdown/SelectionResolverRenderedNativeTest.kt`, `native: frameworks/markdown/SourceRangesNativeTest.kt`: a `PageIndexView` stub at file level; no test body names the type.
- `native: frameworks/discussion/DiscussionConfigRestartNativeTest.kt`, `frameworks/discussion/*`: `DiscussionWriteOutcome` only, a different type.

## IdentityIssue

No Kotlin test exercises `IdentityIssue` alone. The rows below are the tests that read an issue the code recorded (the
list of `IdentityIssue` values, or one variant of it) or that construct one as the expected value. Each is deferred to the
unit that owns the subject. The `Kind` names are stored in the identity-issue table, so the round-trip row is the
behavioral check of `Kind::name`. Em dashes in Kotlin test names are written as ` - `.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| domain/service/AdoptionPassTest.kt | dry-run lists exactly the unmaterialized pages and the would-refuse pages, and writes nothing | deferred | Needs `AdoptionPass`, the harness and `LocalContentStore`, not ported. Asserts the `PatchRefused` issue from the preview |
| domain/service/AdoptionPassTest.kt | materialize: 100% of accepted pages patched (single-insertion byte-diff), second run = zero writes | deferred | Needs `AdoptionPass`, not ported. Asserts the `PatchRefused` issue |
| domain/service/AdoptionPassTest.kt | duplicate-id fixture: the previously-bound path keeps the id, the copy is reassigned and the issue persisted | deferred | Needs `AdoptionPass`, not ported. Asserts a `DuplicateId` value equal to the expected one |
| domain/service/AdoptionPassTest.kt | cross-root duplicate: the higher-ranked root keeps its own id AND the lower-ranked owner keeps theirs (no contest) | deferred | Needs `AdoptionPass`, not ported. Asserts that no `DuplicateId` is recorded |
| domain/service/AdoptionPassTest.kt | a page's id_map-only claim in another root is honored - a cross-root duplicate is not a contest | deferred | Needs `AdoptionPass`, not ported. Asserts that no `DuplicateId` is recorded |
| domain/service/AdoptionPassTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | Needs `AdoptionPass`, not ported. Asserts the `DuplicateId` `keptPath` |
| domain/service/AdoptionPassTest.kt | a root that vanishes BETWEEN the plan and the write aborts the run: no file mutated, no partial binding | deferred | Needs `AdoptionPass`, not ported. Asserts that no issue is persisted |
| domain/service/AdoptionPassTest.kt | a configured root this pass has no source for is untouched - the claimant keeps its own id, no contest | deferred | Needs `AdoptionPass`, not ported. Asserts that no issue is recorded |
| domain/service/AdoptionPassTest.kt | PREVIEW over a same-id page in a sourceless root persists NOTHING - no bind, no row, no issue | deferred | Needs `AdoptionPass`, not ported. Asserts that no issue is recorded |
| domain/service/AdoptionPassTest.kt | a binding under an UNREGISTERED root coexists with the live main claim - no supersede, no issue (detached, D2) | deferred | Needs `AdoptionPass`, not ported. Asserts that no issue is recorded |
| domain/service/IndexIdentityAssignmentsTest.kt | registered but unscanned root keeps its incumbent and reassigns a competing claim | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the `DuplicateId` it records |
| domain/service/IndexIdentityAssignmentsTest.kt | pre-pass id-map loser keeps its duplicate issue while binds replay in order | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the `DuplicateId` order |
| domain/service/IndexIdentityAssignmentsTest.kt | later bind refusal leaves earlier durable effects and the old publication holder | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the recorded issues |
| domain/service/IndexIdentityAssignmentsTest.kt | mixed scan identity and alias issues retain their exact persisted order | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the persisted `IdentityIssue` order |
| domain/service/IndexIdentityAssignmentsTest.kt | direct helper: identity issues are persisted before immediate ordered append | deferred | Needs `IndexIdentityAssignments`, not ported. Asserts the persisted `IdentityIssue` values |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard buffered issues on a live history failure and record them once on retry | deferred | Needs `IndexSourceReader`, not ported. Asserts the buffered `PathSlugCollision` list |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should record issues from a materialized incomplete scan | deferred | Needs `IndexSourceReader`, not ported. Asserts the `PathSlugCollision` value |
| domain/service/IndexSourceReaderIssueBufferingTest.kt | should discard every source buffer when a later source aborts unexpectedly | deferred | Needs `IndexSourceReader`, not ported. Asserts the buffered issues |
| domain/service/IndexBuilderRescanTest.kt | slug collision: raw-byte-order winner owns the path; loser is id-only with a persisted issue | deferred | Needs `IndexBuilder`, not ported. Asserts the `PathSlugCollision` list |
| domain/service/IndexBuilderRescanTest.kt | a page and a sibling folder sharing a slug both resolve - no collision (ADR-0002) | deferred | Needs `IndexBuilder`, not ported. Asserts that no `PathSlugCollision` is recorded |
| domain/service/IndexBuilderRescanTest.kt | a move alias never displaces a new live canonical that claims the vacated path | deferred | Needs `IndexBuilder`, not ported. Asserts the `RedirectConflict` list |
| domain/service/IndexBuilderRescanTest.kt | a pasted copy does NOT take an UNMATERIALIZED page's id: the previously-bound path keeps it (master plan 5.2) | deferred | Needs `IndexBuilder`, not ported. Asserts the `DuplicateId` value |
| domain/service/IndexBuilderRescanTest.kt | two files swapping ids: the claimant reassigns and the abandoned id is RETIRED, not handed over | deferred | Needs `IndexBuilder`, not ported. Asserts the `DuplicateId` value |
| domain/service/IndexBuilderRescanTest.kt | live canonical shadows an alias: the alias is dropped and a redirect_conflict issue persisted | deferred | Needs `IndexBuilder`, not ported. Asserts the `RedirectConflict` value |
| domain/service/IndexBuilderRescanTest.kt | redirect_from claiming a live canonical path is refused with a redirect_conflict issue | deferred | Needs `IndexBuilder`, not ported. Asserts the `RedirectConflict` value |
| domain/service/IndexBuilderRescanTest.kt | redirect_from registers and survives a rescan; scalar form is accepted (the §C2 list collapse) | deferred | Needs `IndexBuilder`, not ported. Asserts that no `RedirectConflict` is recorded |
| domain/service/IndexBuilderRescanTest.kt | redirect_from onto a path already aliased to a DIFFERENT page names the incumbent's BARE id, not its RootedPageId | deferred | Needs `IndexBuilder`, not ported. Asserts the `RedirectConflict` message |
| domain/service/IndexBuilderRescanTest.kt | the first page claiming a redirect_from keeps it when another page makes the same claim | deferred | Needs `IndexBuilder`, not ported. Asserts the `RedirectConflict` list |
| domain/service/IndexBuilderRescanTest.kt | an NFC scan collision is persisted as a path_collision identity issue | deferred | Needs `IndexBuilder`, not ported. Asserts the `PathCollision` list |
| domain/service/IndexBuilderMultiRootTest.kt | within-root loser reuses its own id_map binding even when the named id lives in ANOTHER root - no crash | deferred | Needs `IndexBuilder`, not ported. Asserts the `DuplicateId` value |
| domain/service/IndexBuilderMultiRootTest.kt | a live main claim coexists with an UNREGISTERED root's identical-id binding - no supersede, no issue (D2) | deferred | Needs `IndexBuilder`, not ported. Asserts that no issue is recorded |
| domain/service/IndexBuilderMultiRootTest.kt | per-root URL space: identical slugs in two roots BOTH keep their urlPath and emit DISTINCT root-qualified urls (C3) | deferred | Needs `IndexBuilder`, not ported. Asserts the `PathSlugCollision` root |
| domain/service/WritePipelineTest.kt | CREATE confirmation rejects incomplete, buffered, and unavailable evidence | deferred | Needs `WritePipeline`, not ported. Asserts the `PathCollision` list |
| domain/service/WritePipelineTest.kt | CREATE confirmation rejects absent, wrong-root, unmaterialized, and conflicted assignments | deferred | Needs `WritePipeline`, not ported. Asserts the `PathSlugCollision` and `DuplicateId` lists |
| domain/service/PageIdentityServiceTest.kt | duplicate frontmatter id (copied file): previously-bound path keeps it, copy gets a fresh id + issue | deferred | Needs `PageIdentityService`, not ported. Asserts the `DuplicateId` issue |
| domain/service/PageIdentityServiceTest.kt | the within-root policy ignores supersedability entirely: the previously-bound path keeps the id either way | deferred | Needs `PageIdentityService`, not ported. Asserts the `DuplicateId` issue |
| domain/service/PageIdentityServiceTest.kt | duplicate rescan is stable: a copy with an existing id_map binding keeps it (source ID_MAP), no fresh mint | deferred | Needs `PageIdentityService`, not ported. Asserts the `DuplicateId` issue |
| domain/service/PageIdentityServiceTest.kt | a cross-root duplicate is NOT a contest (per-root identity, C5): BOTH roots keep the same id, no issue | deferred | Needs `PageIdentityService`, not ported. Asserts that no issue is returned |
| domain/service/PageIdentityServiceTest.kt | within-root loser: a mappedId ANOTHER claimant has already won is never reused - it mints fresh | deferred | Needs `PageIdentityService`, not ported. Asserts the `DuplicateId` issue |
| domain/service/CanonicalUrlBuilderTest.kt | same-parent page collision: raw-unsigned-byte-order winner owns the path; loser url is null + issue | deferred | Needs `CanonicalUrlBuilder`, not ported. Asserts the `PathSlugCollision` list |
| domain/service/CanonicalUrlBuilderTest.kt | the tie-break is UNSIGNED byte order: a high UTF-8 byte sorts after every ASCII byte | deferred | Needs `CanonicalUrlBuilder`, not ported. Asserts the `PathSlugCollision` winner |
| domain/service/CanonicalUrlBuilderTest.kt | a losing folder takes its whole subtree out of path space | deferred | Needs `CanonicalUrlBuilder`, not ported. Asserts the `PathSlugCollision` list |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | every IdentityIssue variant survives the record/issues round-trip | deferred | Needs `SqlDelightIdMapRepository` and the app DB, not ported. Asserts every variant, and the stored `Kind` name |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | a path_collision keeps the NFD loser's raw name verbatim - never normalized back into keptPath | deferred | Needs `SqlDelightIdMapRepository`, not ported. Asserts the `PathCollision` `loserRawName` |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | recording the same issue twice keeps one row (re-running adopt never grows the list) | deferred | Needs `SqlDelightIdMapRepository`, not ported. Asserts the issue list |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | the natural key distinguishes roots: the same paths under different roots are two issue rows | deferred | Needs `SqlDelightIdMapRepository`, not ported. Asserts the issue list |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | re-recording an issue whose message changed refreshes it: one row, current guidance | deferred | Needs `SqlDelightIdMapRepository`, not ported. Asserts the `PatchRefused` message |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | dedup holds for variants with absent key columns (the SQLite NULL-distinct-in-UNIQUE trap) | deferred | Needs `SqlDelightIdMapRepository`, not ported. Asserts the issue list |
| frameworks/sqldelight/SqlDelightIdMapRepositoryTest.kt | other_root is the sentinel for EVERY surviving kind: none of them names a second root (direct SQL) | deferred | Needs `SqlDelightIdMapRepository`, not ported. Asserts `IdentityIssue.Kind.entries.size`, which is `Kind::ENTRIES`, and the stored kinds |
| frameworks/sqldelight/AppDbMigrationTest.kt | v10 baseline migrates to v11 preserving EVERY affected table's data, all rows stamped root='main' | deferred | Needs the migration harness and `SqlDelightIdMapRepository`, not ported. Asserts a `PatchRefused` value read back |
| nativeTest/frameworks/sqldelight/AppDbMigrationNativeTest.kt | a v10 database migrates to the current schema in-image with every row stamped main and UNIQUE(id, root) enforced | deferred | Needs the migration harness in the native image, not ported. Asserts a `PatchRefused` read back |
| frameworks/sqldelight/SqlDelightUrlAliasRepositoryTest.kt | canonical-shadow drop: the shadowed alias is removed and recorded as a redirect_conflict issue | deferred | Needs `SqlDelightUrlAliasRepository`, not ported. Asserts the `RedirectConflict` value |
| domain/service/IndexCollaboratorAuthorityTest.kt | identity helper direct surface | not applicable | Reflects over `IndexIdentityAssignments`' JVM fields and constructor. Checks the Kotlin class shape, not behavior |
| domain/service/IndexCollaboratorAuthorityTest.kt | passive schema | not applicable | Compares the JVM field types of a Kotlin index-state class by reflection (`issues` as `java.util.List<IdentityIssue>`). Checks the Kotlin class shape, not behavior |

The 13 test files that name `IdentityIssue` (`rg -l IdentityIssue server/src/test server/src/nativeTest`) are the files of the
rows above. Tests in them that touch no issue are outside this type and have no row. The files that name only
`AmbiguousPageId` or `IdResolution` are in the `service` ledger.

Rust-only tests in this section (no Kotlin counterpart, pinning behavior read from the Kotlin source; the expected names are
the compiled Kotlin `IdentityIssue.Kind.values()` names in order):
`identity_issue::tests::kind_names_are_the_kotlin_constants_in_declaration_order`,
`identity_issue::tests::each_variant_reports_its_own_kind`,
`identity_issue::tests::a_path_collision_keeps_the_raw_loser_name_verbatim`.
