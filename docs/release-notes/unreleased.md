# Unreleased

## Changed

- **Fewer error messages carry JVM runtime text.** The messages below kept Kotlin and Java runtime
  text from 0.7.x. Update scripts and log alerts that match the old text.
  - MCP: a JSON-RPC batch POST still gets a 400, now ending in
    `JSON-RPC batch requests are not supported` instead of naming `kotlinx.serialization` classes. A
    tool argument that is an array or object instead of a string is reported by argument name. A
    malformed JSON body still gets a 400, now ending in `unexpected end of the JSON input` or
    `invalid JSON`, without the `Cannot read Json element ... at path: $` text and the trailing
    `JSON input:` echo.
  - `s3-smoke`: failure lines drop the `IllegalStateException:`, `ObjectStoreException:`,
    `URLParserException:`, `IOException:` and `NumberFormatException:` prefixes. Causes are joined by
    ` <- `. A bad redirect or endpoint port reads `Invalid URL: <url> <- invalid port "<text>"` or
    `port <n> is outside 0 to 65535`. Capture-directory errors always print the path and the OS
    reason, including for missing paths, permission errors and existing files. A refused create
    reads `create was refused with HTTP <status>`. A failed soak reads
    `soak: FAILED (non-blocking, may point to TLS or connection-reuse trouble)` instead of naming an
    internal build gate.
  - Index, identity and adoption errors name a page as `'<path>' in root '<root>'` instead of
    `RootedPath(root=<root>, path=<path>)`.
  - Config errors that read `Required value was null.` now read `a declared root has no local path`
    or `a required config value is missing`.
  - Internal-error messages that read `Key <x> is missing in the map.` now name what is missing,
    for example `no availability probe for root '<name>'` or
    `a section names heading '<id>', which the page does not have`.
  - A search rebuild without a search indexer reports
    `a search index rebuild needs a search indexer, and none was wired into this index builder`.
  - Corrupt-row messages from the app database now name only the enum type, for example
    `No enum constant AgentMode.X` instead of
    `No enum constant com.plainbase.domain.repository.AgentMode.X`. Rows missing a required value
    name it instead of reading `Required value was null.`, for example
    `required column kind is NULL` or `DUPLICATE_ID issue has no page_id`.
