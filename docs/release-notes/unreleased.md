# Unreleased

## Before upgrading

- **Object-store restore boots refuse more mirror states** (see Fixed): a listed file that is
  missing, is not a regular file or is reached through a link, two listed keys that name one file,
  or any symbolic link in the mirror. Remove the cause and restart. For two keys that name one file,
  such as `Guide.md` and `guide.md` on a case-insensitive volume, rename or remove one key in the
  bucket, or keep `DATA_DIR` on a case-sensitive volume. If the restore still fails, stop Plainbase
  and, with a complete local `.git`, remove `DATA_DIR/restore-pending`, which drops the pending
  recovery commit. Case-only name clashes are unsupported on a case-insensitive volume, and every
  object-storage start now logs a warning when `DATA_DIR/mirror` is on one.
- **Object-store restore boots also abort when the orphan sweep's mirror walk is incomplete**, for
  example on an unreadable mirror directory or file. Fix the permissions under `DATA_DIR/mirror`
  and restart.
- **Object-store mirror writes and deletes refuse keys under a symlinked mirror directory** (see
  Changed). Replace links in `DATA_DIR/mirror` with real directories.
- **Object-store boots, restores and the offline commands that hydrate the mirror refuse a bucket
  that spells one path two ways for different files**, on every platform. For example, `café/` may
  be written once with a composed `é` and once as `e` plus a combining accent (Unicode NFC and
  NFD), or a file and a folder may be named that way. The error names the keys. Rename one
  spelling, then start again. A running server warns that the next start will refuse when such a
  pair first appears, and again only when the pair it reports changes.
- **On filesystems that keep NFC and NFD names apart, object-store boots also refuse** when a twin
  spelling hydrate removes from `DATA_DIR/mirror`, or on a restore the spelling it keeps, holds an
  unlisted file with an unconfirmed change, when any twin spelling holds a symbolic link, when a
  twin cannot be read or removed, when the boot cannot record that a twin's pages must
  be fetched again, or when a twin turns up in a folder the boot could not read before.
  - For an unrecorded refetch, fix the state directory, then start again.
  - For an unconfirmed change, move the named file out of `DATA_DIR/mirror`, start again, then add
    its content back through Plainbase: the moved edit is in neither the bucket nor the mirror.
  - For permissions, fix them and start again.
  - For a link, replace links in `DATA_DIR/mirror` with real directories, as above.
- **On every filesystem, object-store boots, restores and the offline commands that hydrate the
  mirror also refuse** to replace a mirror file where the bucket lists a folder of that name, or a
  mirror folder where it lists a file, when that entry is or holds an unlisted file with an
  unconfirmed change, when it holds a symbolic link, when it cannot be read or removed, when the
  boot cannot record that the listed pages must be fetched again, or when such an entry turns up in
  a folder the boot could not read before. The remedies are the same as for twin spellings above.
  These refusals apply to ordinary and offline starts too.

## Added

- **Public read-only mode.** Set `PLAINBASE_PUBLIC=1` or `public = true` to serve pages, search,
  and the reader UI anonymously with writes, discussions, and history disabled. The `reindex` lock
  message now notes that the admin endpoint is not served in public mode.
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
- **The header search keeps its 480px cap as the window narrows.** Below 1280px it no longer
  stretches across the header or jumps at that width, and the logo and header buttons keep their
  full size. It stays centered until the window gets narrow, then moves off center and shrinks.
- **Mermaid diagrams no longer show their source while they load.** The source stays hidden until the
  diagram appears. If a diagram takes longer than about 3 seconds, its source is shown until the
  diagram replaces it. A diagram that fails to render still shows its source with a notice.
- **Read-only controls apply in every installation.** When every root is read-only, Plainbase hides
  **New** and **New page here**. For a read-only root, `/new` opens no dialog and `?mode=edit` shows
  the page in the reading view.
- **Object-store polling removes every equivalent stale spelling of a file it applies.** It never
  adds a second spelling of a folder, or a file beside an equivalent folder, and warns instead.
- **On filesystems that keep NFC and NFD names apart, a folder the bucket respelled needs a restart
  for as long as its old mirror folder survives.** The poll prunes the old folder once the bucket
  holds none of its files, and the next
  poll fetches the new spelling. Until then, pages there keep their previous bytes, saves and
  creates there fail with a retryable error before reaching the bucket, and search keeps pages
  deleted from the bucket anywhere in that root. A create before the first poll that lists the new
  spelling can still add the old one; the next start then refuses the bucket until one key is
  renamed. A save of a file the bucket renamed this way fails the same way until the next poll
  fetches the new name and its scan finishes, or until the next start if the page has an
  unconfirmed change.
- **Creates under a folder the bucket spells two ways fail** until one spelling is renamed.
- **Object-store creates, saves and writes of a path with a `\` or drive-prefix segment** (such as a
  folder `a\b` or `C:`) **fail before reaching the bucket.** Creates report an invalid location.
  Before, they stored an object the bucket listing skips, and the next start removed the page from
  the mirror.
- **On filesystems that keep NFC and NFD names apart, object-store boots delete ignored and
  dot-prefixed entries inside a twin spelling hydrate removes** along with its other entries.
  Hydrate skips such keys
  when it lists the bucket, so they are not fetched again.
- **On every filesystem, object-store boots delete ignored and dot-prefixed entries inside a stale
  mirror folder** where the bucket now lists a file of the same name. These local-only files used
  to survive ordinary boots.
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
- **Leaving the editor with unsaved changes asks first.** Moving to another Plainbase page, search
  results, Back and Forward, Done, Discard and New page ask in Plainbase's own dialog. Browsers also
  warn before a reload or closing the tab.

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
- Object-store hydrate keeps the bucket's spelling of a twin folder or file, removes the others, and
  fetches the listed pages again; a failed fetch keeps the kept copy readable. A spelling left by
  an interrupted cleanup is fetched again as well. Bucket-absent twins
  are removed, and a restore no longer commits the deletion of a protected file hidden in a twin.
- Object-store saves and creates use the bucket's spelling of a folder. A save after a bucket
  respell no longer reports the page as deleted. A create no longer adds a second spelling, or a
  file where the bucket has a folder (or the reverse). A save made just after a new folder arrives
  no longer creates a second spelling of it.
- Object-store restore boots no longer refuse on every start when the mirror holds a file where the
  bucket lists a folder of the same name, or a folder where it lists a file, and ordinary boots now
  serve those pages at boot. Restore boots also no longer refuse on a
  remembered former file where the bucket now lists a folder, or on a remembered page inside a
  former folder the bucket now lists as a file, even when the mirror folder was deleted and its
  state survived. A bucket that lists both `docs` and `docs/x.md` still refuses restore boots, a
  running server's poll does not do this replacement, and case-only name clashes stay unsupported
  on a case-insensitive volume.
- A page whose object-store fetch failed is fetched again by the running server, even with an
  unsaved change pending.
- When the object-store mirror was lost, restore reconciles now replace a tip file with a listed
  folder of the same name, or a folder with a listed file, instead of failing.
- Git recovery commits include the bucket's `_folder.yaml` files, including at the root and
  when their contents are invalid UTF-8.
- Folder indexes keep their own address when a page owns the folder URL, and live folder URLs take
  precedence over aliases.
- Discussion threads show the local purge label and action help when authentication is off and the
  session route returns 404.
