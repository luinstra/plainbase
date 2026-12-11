# Unreleased

## Added

- **A macOS desktop app, built from source.** On Apple Silicon, `mise run desktop:build` bundles an
  unsigned `Plainbase.app`: a window on Plainbase's own web page. It loads a remote URL from its
  settings, or else attaches to the local server on the configured port or starts its bundled
  `plainbase serve` and stops it on quit. In local mode, with nothing on the port, local storage, no
  `plainbase.toml` or `plainbase.conf` and no `CONTENT_DIR`, its first run asks for a documents
  folder and writes `DATA_DIR/plainbase.toml`. Releases do not include the app yet. See
  `desktop/README.md` for its behavior and limitations.

## Changed

- **The sidebar can be resized, and long tree titles stay whole.** Drag the sidebar's right edge, or
  focus the handle there and use the arrow keys, Home and End, to set a width from 224 to 480px. The
  width is kept on the device across reloads and restarts. Long page and folder titles no longer end
  in an ellipsis: the sidebar scrolls sideways to show them.
- **The header search stays centered and at most 480px wide.** Below 1280px it no longer stretches
  across the header or jumps at that width, and the logo and header buttons keep their full size. On
  a narrow window it moves off center and then shrinks.
- **Mermaid diagrams no longer show their source while they load.** The source stays hidden until the
  diagram appears. If a diagram takes longer than about 3 seconds, its source is shown until the
  diagram replaces it. A diagram that fails to render still shows its source with a notice.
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
  - Corrupt-row messages from the app database name the stored value without JVM class names, for
    example `unknown AgentMode value 'X'` instead of
    `No enum constant com.plainbase.domain.repository.AgentMode.X`. Rows missing a required value
    name it instead of reading `Required value was null.`, for example
    `required column kind is NULL` or `DUPLICATE_ID issue has no page_id`.
  - Discussion, anchor, config input, local protocol and roots-file errors that read
    `Failed requirement.`, `List is empty.`, `List has more than one element.` or `Input length = N`
    now say what was wrong, for example `discussion limit is out of range` or
    `a secret input records only its presence`.
  - A stored id that is not 16 bytes reads `expected 16 UUID bytes, found N` instead of
    `Expected exactly 16 bytes, but was [...] of size N`.
  - A configured path, `DATA_DIR` or object-storage key containing NUL fails with
    `path contains a NUL character: <path>` instead of `Nul character not allowed: <path>`.
  - The cause given for a root `includes` or `excludes` entry that `is not a valid glob` reads
    `invalid glob '<glob>': <fault>`, plus ` at position <n>` when the fault's position is known,
    for example `invalid glob '[a-': unclosed '['`, instead of a Java regex message such as
    `Missing '] near index 3` followed by the pattern on its own line (and a caret line when the
    index falls inside the pattern).
  - The rename and hard-link warnings read `atomic rename unsupported for <path>; ...`,
    `hard link failed for <path>: <OS error>; ...` and
    `hard link failed for asset <path>: <OS error>; ...` instead of starting with
    `ATOMIC_MOVE unsupported` or `createLink`. Update log matchers.
- **Messages no longer carry internal planning labels.** The boot refusals for a data directory
  shared with a content root no longer end in `(§4 separation)`. `root remove` output, the
  dropped-frontmatter-key, unreadable-checkpoint, nested-directory watch and dirty-page journal
  warnings, and the MCP `search` tool's `q` description drop references such as `(C5)`, `(§C2)`,
  `(advisory, §B3)`, `§B1`, `in C0` and `(the PB-SEARCH-1 §A1 grammar)`. Update scripts and log
  alerts that match the old text.

## Security

- **serde_json 1.0.157.** The server updates serde_json for
  [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649) (deserializing `RawValue` from a
  map skips JSON validation), [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650)
  (parsing a `Value` from untrusted input can overflow the stack) and
  [RUSTSEC-2026-0659](https://rustsec.org/advisories/RUSTSEC-2026-0659) (a `bool` map key can produce a
  non-UTF-8 error message).
