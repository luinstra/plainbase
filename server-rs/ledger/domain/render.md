# Ledger: plainbase-domain, package `render`

Kotlin tests are under `server/src/test/kotlin/com/plainbase/` (JVM). Paths marked `native:` are under
`server/src/nativeTest/kotlin/com/plainbase/`. Rust tests are `#[cfg(test)] mod tests` in
`server-rs/crates/plainbase-domain/src/render/<file>.rs`, written as `<file>::<test>`.

## Unit: MarkdownRenderer

Ported in this unit: `MarkdownRenderer` (the render port), `RenderedPage`, `SourceBlockKind`, `SourceBlock`,
`RenderedSection`. `HeadingSlugger` and `HeadingIdAllocator` belong to another unit and are recorded under that unit's
heading.

No Kotlin test exercises these files alone, so no Kotlin test is ported here. Two Rust tests have no Kotlin counterpart:
`markdown_renderer::port_is_object_safe_and_send_sync` is a compile-time check, and
`markdown_renderer::source_block_kind_orders_by_declaration` pins the order Kotlin's `Enum` compares by.

Row rule: a row exists for each Kotlin test whose subject is the `MarkdownRenderer` port or its Markdown adapter, or
whose assertions read `RenderedPage`, `SourceBlock`, `SourceBlockKind` or `RenderedSection` values from the port.
Every row is `deferred`: the adapter lives in plainbase-markdown and is not ported. A test whose subject is a consumer
(selection resolver, route, link checker) is listed under "Left out". Em dashes in Kotlin test names are written as
` - `.

| Kotlin file | Kotlin test name | Rust test | Reason |
| --- | --- | --- | --- |
| test/frameworks/markdown/SourceRangesTest.kt | broken link occurrence ranges identify exact bytes instead of the paragraph or reference definition | deferred | Markdown adapter. Asserts `SourceBlock` and link byte ranges from `render` |
| test/frameworks/markdown/SourceRangesTest.kt | source ranges map rendered blocks and headings to raw UTF-8 bytes | deferred | Markdown adapter. Asserts `SourceBlock` byte ranges and `headings` |
| test/frameworks/markdown/SourceRangesTest.kt | each mapped rendered block has one source attribute across the supported block corpus | deferred | Markdown adapter. Asserts `SourceBlock` coverage across the block corpus |
| test/frameworks/markdown/SourceRangesTest.kt | escaped HTML blocks preserve Flexmark core output and map container source spans | deferred | Markdown adapter. Asserts `SourceBlock` kind `HtmlBlock` and container spans |
| test/frameworks/markdown/SourceRangesTest.kt | escaped HTML comments carry source ranges across line endings and containers | deferred | Markdown adapter. Asserts `SourceBlock` kind `HtmlBlock` ranges |
| test/frameworks/markdown/SourceRangesTest.kt | literal source slices keep paragraph endings and distinguish fenced from indented code endings | deferred | Markdown adapter. Asserts `SourceBlock` spans for `Paragraph` and `Code` |
| test/frameworks/markdown/SourceRangesTest.kt | callout wrapper range retains its removed marker line | deferred | Markdown adapter. Asserts `SourceBlock` range of the callout wrapper |
| test/frameworks/markdown/SourceRangesTest.kt | callout body paragraph range retains the removed NOTE marker line | deferred | Markdown adapter. Asserts `SourceBlock` range of the callout paragraph |
| test/frameworks/markdown/SourceRangesTest.kt | leading-indented blockquote code starts no earlier than its blockquote | deferred | Markdown adapter. Asserts `SourceBlock` starts of `Blockquote` and `Code` |
| test/frameworks/markdown/SourceRangesTest.kt | leading-indented list item code starts no earlier than its list item | deferred | Markdown adapter. Asserts `SourceBlock` starts of `ListItem` and `Code` |
| test/frameworks/markdown/SourceRangesTest.kt | fragment rendering keeps leading thematic breaks and setext headings as body Markdown | deferred | Markdown adapter. Asserts `renderFragment` output |
| test/frameworks/markdown/SourceRangesTest.kt | fragment rendering escapes HTML and keeps link rewriting | deferred | Markdown adapter. Asserts `renderFragment` output |
| test/frameworks/markdown/RenderDeterminismTest.kt | determinism: $rel renders byte-identical (warm renderer vs a fresh one) (one dynamic test per fixture) | deferred | Markdown adapter. Compares whole `RenderedPage` values for equality, including `headings`, `links`, `sections` and `blocks` |
| test/frameworks/markdown/SectionPipelinePropertyTest.kt | sections partition the body: per-section word sequences match the oracle exactly | deferred | Property test over `RenderedSection` text (name read, body not read in full). Needs the adapter; the generator alphabet and case count must match the Kotest generator it uses |
| test/frameworks/markdown/ProductFixtureRenderTest.kt | should render the rooted asset URL when the product fixture in $source is indexed | deferred | Markdown adapter. Asserts the rewritten asset URL in `RenderedPage.html` |
| test/frameworks/markdown/RenderCorpusPerfTest.kt | 1,000-page + 20-large corpus: render-at-index warm p95 < 300 ms (R14 policy) | deferred | Performance gate over `render`. Needs the adapter and the corpus |
| test/frameworks/markdown/RenderBridgeTest.kt | reference destinations remain inert and escaped without changing source markers | deferred | Markdown adapter. Asserts `RenderedPage.html`, including that the `data-pb-src` block attribute is present |
| test/frameworks/markdown/RenderBridgeTest.kt | heading-id bridge [$group]: rendered HTML ids reproduce the frozen goldens (one dynamic test per `heading-ids.tsv` group) | deferred | Markdown adapter. Asserts `RenderedPage.headings` ids and the HTML `id` attributes against the golden |
| test/frameworks/markdown/RenderBridgeTest.kt | link bridge row $rowNo: "$link" renders as $outcomeClass (one dynamic test per renderable `link-resolution.tsv` row) | deferred | Markdown adapter. Asserts rewritten or inert links in `RenderedPage.html` against the golden |
| test/frameworks/markdown/HeadingsListTest.kt | deploy-guide.md headings: document order, levels, and PB-SLUG-1 ids | deferred | Markdown adapter. Asserts `RenderedPage.headings` id, level and text |
| test/frameworks/markdown/HeadingsListTest.kt | PB-SLUG-1 text extraction keeps code-span / link / emphasis text and strips markup | deferred | Markdown adapter. Asserts `RenderedPage.headings` text and byte range |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | renders every supported callout with a fixed accessible title | deferred | Markdown adapter. Asserts `RenderedPage.html` and `sections` text |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | recognizes marker-only, CRLF, and lazy-continuation callouts | deferred | Markdown adapter. Asserts `RenderedPage.html` and `sections` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | keeps ordinary, unknown, later, escaped, entity, code, and defined-reference markers ordinary | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | renders checked, unchecked, nested, ordered, and loose task items with source text once | deferred | Markdown adapter. Asserts `RenderedPage.html` and `sections` text |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | preserves headings, links, nested callouts, and blocked-link behavior in one AST | deferred | Markdown adapter. Asserts `RenderedPage.headings`, `html` and `sections` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | keeps duplicate heading ids, body text, references, and hostile HTML exact across callout containers | deferred | Markdown adapter. Asserts `RenderedPage.headings`, `sections` and `html` |
| test/frameworks/markdown/CalloutsTaskListsTest.kt | renders the same callout deterministically on repeated renders | deferred | Markdown adapter. Compares two whole `RenderedPage` values with data-class equality |
| test/frameworks/markdown/SanitizationTest.kt | raw <script> in Markdown is escaped to visible text, not live markup | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | raw <img onerror=…> in Markdown is escaped to visible text | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | javascript: link renders inert (blocked_scheme, no href) | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | data: link renders inert (blocked_scheme, no href) | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | ftp: link renders inert - allowlist, not blocklist (a non-dangerous scheme is still blocked) | deferred | Markdown adapter. Asserts `RenderedPage.links` and `html` |
| test/frameworks/markdown/SanitizationTest.kt | core autolink <javascript:…> is routed through the allowlist and rendered inert | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | reference-style javascript: link renders inert (no live href) | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | reference-style data: link renders inert (no live href) | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | reference-style image with javascript: target renders inert (no live src) | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | inline Markdown image with javascript: target drops src (inert) | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | mailto: autolink stays a live link (allowlist permits mailto) | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | undefined reference `[TODO]` is literal text, not a routed (broken) link | deferred | Markdown adapter. Asserts `RenderedPage.links` is empty and `html` |
| test/frameworks/markdown/SanitizationTest.kt | allowed-url with an embedded quote is href-escaped, no attribute break-out | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/SanitizationTest.kt | http(s) autolink <https://example.com> stays live | deferred | Markdown adapter. Asserts `RenderedPage.html` |
| test/frameworks/markdown/FrontmatterBridgeTest.kt | trailing-space opener is NOT frontmatter - the head is body content, no values parsed | deferred | Markdown adapter with `FrontmatterReader`. Asserts the body slice in `RenderedPage.html` |
| test/frameworks/markdown/FrontmatterBridgeTest.kt | ... closer is accepted by the detector and values still parse | deferred | Markdown adapter with `FrontmatterReader`. Asserts `RenderedPage.html` |
| test/frameworks/markdown/FrontmatterBridgeTest.kt | BOM-prefixed opener is detected after byte 3 and frontmatter is recognized | deferred | Markdown adapter with `FrontmatterReader`. Asserts `RenderedPage.html` |
| native:frameworks/markdown/SourceRangesNativeTest.kt | brokenLinkOccurrenceUsesStrictUtf8ByteBoundaries | deferred | Native image. Asserts link byte ranges in `RenderedPage` under strict UTF-8 |
| native:frameworks/markdown/SourceRangesNativeTest.kt | malformedUtf8DisablesRangesWhileReplacementRenderingRemainsAvailable | deferred | Native image. Asserts `RenderedPage` with replacement rendering and no ranges |
| native:frameworks/markdown/SourceRangesNativeTest.kt | validMultibyteUtf8RangeUsesByteOffsets | deferred | Native image. Asserts `SourceBlock` byte offsets over multibyte text |
| native:frameworks/markdown/CalloutsTaskListsNativeTest.kt | native renderer handles callout task list and blocked link | deferred | Native image. Asserts `RenderedPage` output of the Markdown adapter |

## Left out (subject is not the render port)

- `test/frameworks/markdown/SelectionResolverRenderedTest.kt`, two tests (`rendered block offsets narrow a multibyte selection`,
  `snapping to a rendered paragraph keeps its crlf`) and `native:frameworks/markdown/SelectionResolverRenderedNativeTest.kt`,
  one test (`renderedBlockOffsetsNarrowMultibyteSelection`): the subject is `SelectionResolver`, which takes
  `List<SourceBlock>` as input. Owned by the discussion unit.
- `test/domain/render/HeadingIdsGoldenTest.kt` and `test/domain/render/HeadingSluggerPropertyTest.kt`: the subject is
  `HeadingSlugger` (PB-SLUG-1), owned by the HeadingSlugger unit. `GoldenTsv.kt` is a helper.
- `test/frameworks/markdown/FrontmatterExtractionTest.kt`, all tests: the subject is `FrontmatterReader`; it never calls
  the renderer.

## Handed to owning units (not in this file)

These files reference the render types, but their assertions are about a consumer. Their rows belong in the ledger of
the unit that ports that consumer.

- `test/frameworks/ktor/` and `test/frameworks/mcp/` files that reference the render types by grep, for example
  `MarkdownRouteTest.kt` and `RestRedirectTest.kt` (route and MCP units). Their subjects are routes, not the port.
  `RestGoldenTest.kt:120` and `PreviewRouteTest.kt:53` only check that a `data-pb-src` attribute is present in route
  HTML; no route test asserts a `SourceBlock` byte range. `SelectionResolver*` tests take `SourceBlock` as input.
- `test/domain/service/` files that reference the render types by grep, for example through `IndexBuilder`,
  `IndexSnapshotAssembler`, `LinkChecker` or `WritePipeline` (service units; see `search.md` for the same list).
- Rows here are from test names and the first lines of each body. The unit that ports a test reads its body before
  porting it, and a row whose assertion turns out to be about a consumer moves to that consumer's ledger.
