# Unreleased

## Before upgrading

- **Object-store restore boots refuse more mirror states** (see Fixed): a listed file that is
  missing, is not a regular file or is reached through a link, two listed keys that name one file,
  or any symbolic link in the mirror. Remove the cause and restart. For two keys that name one file,
  such as `Guide.md` and `guide.md` on a case-insensitive volume, rename or remove one key in the
  bucket, or keep `DATA_DIR` on a case-sensitive volume. If it persists, stop Plainbase and, with a
  complete local `.git`, remove `DATA_DIR/restore-pending`, which drops the pending recovery commit.
- **Object-store restore boots also abort when the orphan sweep's mirror walk is incomplete**, for
  example on an unreadable mirror directory or file. Fix the permissions under `DATA_DIR/mirror`
  and restart.
- **Object-store mirror writes and deletes refuse keys under a symlinked mirror directory** (see
  Changed). Replace links in `DATA_DIR/mirror` with real directories.

## Added

- **Public read-only mode.** Set `PLAINBASE_PUBLIC=1` or `public = true` to serve pages, search,
  and the reader UI anonymously with writes, discussions, and history disabled. The `reindex` lock
  message now notes that the admin endpoint is not served in public mode.

## Changed

- **Read-only controls apply in every installation.** When every root is read-only, Plainbase hides
  **New** and **New page here**. For a read-only root, `/new` opens no dialog and `?mode=edit` shows
  the page in the reading view.
- **Object-store mirror writes and deletes refuse a key under a symlinked mirror directory**,
  including the writes that apply a save or heal the mirror from the bucket. Such a key no longer
  counts as held by the mirror, and a strict restore boot aborts on it.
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

## Fixed

- Reader links with non-ASCII names now open folder landings, highlight the sidebar, redirect
  aliases, and enable New on editable pages.
- Permanent redirects from old page URLs now send `Cache-Control: no-store`, so browsers can reach
  pages created later at those URLs.
- Object-store mirror scans now stay incomplete when a file cannot be inspected, preventing
  the index from retiring pages based on a partial walk.
- Object-store restore boots abort if the orphan sweep's mirror walk is incomplete. Git's
  recovery commit follows the bucket listing, and the restore aborts when the mirror holds a
  symbolic link, when a listed file is missing, is not a regular file, or is reached through a
  link, or when two listed keys name one mirror file, such as `Guide.md` and `guide.md` on a
  case-insensitive volume.
- When the object-store mirror was lost, restore reconciles now replace a tip file with a listed
  folder of the same name, or a folder with a listed file, instead of failing.
- Git recovery commits include the bucket's `_folder.yaml` files, including at the root and
  when their contents are invalid UTF-8.
- Folder indexes keep their own address when a page owns the folder URL, and live folder URLs take
  precedence over aliases.
- Discussion threads show the local purge label and action help when authentication is off and the
  session route returns 404.
