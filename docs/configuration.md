# Configuration

Plainbase reads file settings from `DATA_DIR/plainbase.toml`. The root CLI maintains
`DATA_DIR/roots.toml`. The [reference table](#reference-table) lists the environment variables
and their file equivalents. Root declarations and theme selections are file-only.

## Logging and command channels

Operational logs go to stderr. These settings are environment-only and take effect on restart:

| Env var | Default | Effect |
|---|---|---|
| `PLAINBASE_LOG_FORMAT` | `plain` | Set to `json` for JSON Lines. Other values use readable text. |
| `PLAINBASE_LOG_LEVEL` | `INFO` | Filters operational logs. Levels are `OFF`, `ERROR`, `WARN`, `INFO`, `DEBUG`, and `TRACE` (`ALL` is an alias for `TRACE`). Names are case-insensitive. Unrecognized values use `DEBUG`. |
| `PLAINBASE_COMMAND_EVENTS` | `plain` | Set to `json` for typed events on stderr. The public CLI refuses values other than `plain` or `json`. The `paths` command uses its own output and ignores this variable. |

The container image sets both format variables to `json`. The MCP library keeps its own threshold
of `WARN`. Command results and reports use stdout,
including one-time token plaintext. Usage errors and expected refusals use stderr. The
`adopt --write-ids` pre-write event is flushed before mutation and goes to stdout in `plain` mode or
stderr in `json` mode, independent of the operational log level.

## Env-wins-over-file, restart-only

Environment variables keep their existing names and take precedence over corresponding file settings.
Either source can enable [public mode](#public-read-only-mode). `false` cannot override `true`.
A set-but-blank `PLAINBASE_AUTH_MODE` selects `off`, including when the file selects another mode.
Unset it to use the file's mode. Supply `PLAINBASE_PROXY_SECRET` via the service environment.
Plainbase loads configuration once on startup.

Plainbase 0.8 uses TOML ([ADR-0017](decisions/0017-toml-config-at-cutover.md)). If a TOML file and
its legacy `.conf` counterpart coexist, the loader uses TOML and logs a warning
`Ignoring <legacy path> because <TOML path> is present.` Legacy-only configuration must be
[converted before starting](operating-plainbase.md#upgrading-to-08-and-rolling-back). A damaged TOML
file must be repaired or restored before startup.

## Address inputs and trusted-proxy CIDRs

`PLAINBASE_HOST` is passed to the server as configured. The bind guard treats only the case-insensitive,
unbracketed `localhost`/`ip6-localhost` aliases and numeric loopback literals as loopback; another hostname is
fail-closed as exposed and is never resolved by the guard. Numeric IPv4 values must be four ASCII
decimal octets (`0`–`255`), with no abbreviations or leading-zero forms; IPv4 zone suffixes are rejected.
IPv6 zones are stripped for classification, and IPv4-mapped IPv6 literals retain their IPv4 CIDR behavior.

An optional host port accepts only ASCII decimal `0`–`65535`; bracketed IPv6 uses `[address]:port`.
Malformed ports, bracketed aliases, hostnames, Unicode digits and dotted-hex forms are rejected by
the security predicates. `PLAINBASE_TRUSTED_PROXY` is a comma-separated list of numeric CIDRs and
is validated at config load; a malformed entry fails fast naming `PLAINBASE_TRUSTED_PROXY`.

## Data and content path selection

An explicit nonblank `DATA_DIR` wins without consulting HOME. Relative values resolve against the
launch CWD; spaces and Unicode are preserved, and a literal `~` is not expanded by Plainbase.
Empty or whitespace-only `DATA_DIR` is rejected. When absent, HOME must
be a nonblank, valid absolute environment path; state/config use its `.plainbase` child directly.
Service managers and cron must supply a valid HOME or an absolute `DATA_DIR`.
Resolution creates no state and does not fall back after an open/write failure. Choose the state
directory through the environment. `plainbase.toml` has no setting to move it.

Use `plainbase paths --json` to inspect the selected state directory and the two TOML paths without
starting the server. Its JSON reports `context.dataDir`, `context.invocationCwd`, and the paths
`configFiles.operator` and `configFiles.managedRoots`. It checks path selection and the legacy-directory
guard and reports `configuration: "not_checked"` without opening either file or creating state.
An explicit `DATA_DIR` pointing at the default directory still reports explicit selection.

App-owned state includes sensitive authentication data: user records/password hashes, sessions,
tokens and permissions. Access follows the existing filesystem permissions, ACLs and process umask;
the home default adds no new permission-provisioning behavior. Require a private HOME containing the
default state, or a private default state directory; an explicit DATA_DIR must also be appropriately
restricted. Set `umask 077` in the creating/launching shell before creating new operator-owned state
to mask group/other permissions on newly created files and directories, subject to filesystem/ACL
semantics. Changing umask does **not** retroactively restrict existing files or directories; review
their access separately. The desktop app's first run creates a missing DATA_DIR with mode 0700 and
writes `plainbase.toml` there with mode 0600.

Without explicit `DATA_DIR`, any entry named `plainbase.db`, `plainbase.db-wal`, `plainbase.db-shm`,
`plainbase.toml`, `roots.toml`, `plainbase.conf`, `roots.conf`, `roots.conf.bak`, `custom.css`,
or `themes` in launch-CWD `data`
causes a refusal unless that directory is proven to be the selected home directory itself.
This read-only check includes malformed entries and dangling symlinks; inaccessible evidence and
a dangling `data` symlink also refuse. Empty/unrelated or derived-cache-only `data` directories do
not count. No parent/home search is performed. Theme names are deliberately conservative: even an
unrelated `data/themes` can refuse. Set explicit absolute `DATA_DIR` to state your intent.
This is an upgrade guard, with no guarantee against hostile concurrent filesystem replacement.
See the [offline migration guide](operating-plainbase.md#offline-migration-to-the-home-directory).

`CONTENT_DIR` still defaults to `./content`. Relative CONTENT_DIR, file `contentDir`, and
`roots.*.path` resolve against launch CWD, never HOME or the config-file location. Sharing home
state does not make content selection independent of CWD. Use absolute content/root paths before
changing CWD; the existing boot checks still apply. Documents are not moved. Container overrides
such as `DATA_DIR=/data` retain their meaning.

With a local document root at HOME itself (`CONTENT_DIR=$HOME` or a configured root with that path),
the default `$HOME/.plainbase` state occupies the root's reserved Discussions namespace.
Use a separate document root, or choose an explicit `DATA_DIR` outside that reserved namespace.
Plainbase checks this placement before startup.

## Reference table

| Env var | Config path | Default |
|---|---|---|
| `CONTENT_DIR` | `contentDir` | `./content` |
| `DATA_DIR` | env only | `$HOME/.plainbase` |
| `HOME` | env only | required when `DATA_DIR` is unset |
| `PLAINBASE_HOST` | `host` | `127.0.0.1` |
| `PLAINBASE_PORT` | `port` | `8080` |
| `PLAINBASE_MAX_WRITE_BODY_BYTES` | `maxWriteBodyBytes` | 1 MiB |
| `PLAINBASE_MAX_ASSET_BYTES` | `maxAssetBytes` | 10 MiB |
| `PLAINBASE_PUBLIC` | `public` | `false` |
| `PLAINBASE_AUTH_MODE` | `auth.mode` | `off` |
| `PLAINBASE_TRUSTED_PROXY` | `auth.trustedProxy` | `[]` (comma-separated numeric CIDRs in env) |
| `PLAINBASE_PROXY_SECRET` | `auth.proxySecret` | none (required in `proxy` mode) |
| `PLAINBASE_PROXY_IDENTITY_HEADER` | `auth.proxyIdentityHeader` | `X-Forwarded-User` |
| `PLAINBASE_INSECURE_HTTP` | `auth.insecureHttp` | `false` |
| `PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS` | `auth.agentDirectCommit.globs` | `[]` |
| `PLAINBASE_MCP_ALLOWED_HOSTS` | `auth.mcpAllowedHosts` | fail-closed bind-host default |
| `PLAINBASE_MCP_ALLOWED_ORIGINS` | `auth.mcpAllowedOrigins` | fail-closed bind-host default |
| `PLAINBASE_GIT_ENABLED` | `git.enabled` | auto-detect |
| `PLAINBASE_GIT_AUTHOR_NAME` | `git.authorName` | `Plainbase` |
| `PLAINBASE_GIT_AUTHOR_EMAIL` | `git.authorEmail` | `plainbase@localhost` |
| `PLAINBASE_STORAGE_BACKEND` | `storage.backend` | `local` |
| `PLAINBASE_S3_ENDPOINT` | `storage.object.endpoint` | none (required in `object` mode, HTTPS unless insecure HTTP is enabled) |
| `PLAINBASE_S3_BUCKET` | `storage.object.bucket` | none (required in `object` mode) |
| `PLAINBASE_S3_ACCESS_KEY_ID` | env only | none (required in `object` mode) |
| `PLAINBASE_S3_SECRET_ACCESS_KEY` | env only | none (required in `object` mode) |
| `PLAINBASE_S3_REGION` | `storage.object.region` | `auto` (R2) |
| `PLAINBASE_S3_PREFIX` | `storage.object.prefix` | `""` |
| `PLAINBASE_S3_PATH_STYLE` | `storage.object.pathStyle` | `true` (R2 account endpoint) |
| `PLAINBASE_S3_POLL_SECONDS` | `storage.object.pollSeconds` | `60` |
| file only | `theme.light` (CSS or scheme file) | bundled light definition |
| file only | `theme.dark` (CSS or scheme file) | bundled dark definition |
| file only | `theme.named.<name>.light` and `.dark` (a named pair) | bundled definition for that mode |
| file only | `theme.roots.<root>` (a theme name) | no named pair |

Any `storage.object.*` key set while `storage.backend=local` is ignored with a single startup warning
that names the keys (a shared `plainbase.toml` across a local and an object deploy stays legal). In
`object` mode `CONTENT_DIR` is ignored (the bucket is the authority); an explicitly-set `CONTENT_DIR`
warns.

**`object` mode** makes an S3-compatible bucket the authoritative content store. Plainbase rebuilds
the mirrored content in `DATA_DIR/mirror` from the bucket at boot. With Git enabled, stop Plainbase
and preserve `DATA_DIR/mirror/.git` or verify that the remote bundle contains its current tip before
discarding the mirror. The bucket MUST offer **strong read-after-write and strong LIST consistency** (R2 and AWS
S3 do); an eventually-consistent-LIST backend can transiently reap a just-saved page from the mirror. See
[operating-plainbase.md](operating-plainbase.md#object-storage-backend-storagebackendobject). At startup `serve` (and offline `adopt --write-ids` / `reindex`) HYDRATE the mirror from
the bucket before serving, so a fresh install pulls the whole corpus down first. The first bucket LIST
doubles as a fail-closed TLS/signature self-check: an unreachable endpoint, a rejected certificate, or a
bad signature makes startup **refuse with an operator-actionable message and exit** rather than serve a
stale or empty tree (never disable certificate validation to work around a TLS failure - fix the endpoint
or this host's CA trust). Git history over the object backend IS available: set
`PLAINBASE_GIT_ENABLED=true` to commit every save into `DATA_DIR/mirror` and ship a bucket-backed
`history.bundle` to recover commit-grained history after a `DATA_DIR` loss. Leave git unset/false to run object mode without history. See the
[object-storage deploy guide](deploy/object-storage.md) for a zero-to-serving R2 walkthrough (IAM,
migration, platform support), [operating-plainbase.md](operating-plainbase.md#backups) for the
object-mode backup guidance, and [ADR-0010](decisions/0010-object-storage-backend.md) for the design
record.

## Root names are top-level URL segments

Page URLs are `/{root}/{path}`, so a root's name IS a top-level URL segment on this server. The required
primary root is named `docs`. Two
rules follow from that - one on the SHAPE of a name, one on the segments the product already owns or
expects to grow into - and each is a refusal naming the offending root, at boot and at `plainbase root
add` alike.

**The shape.** A root name is a lowercase slug - `[a-z][a-z0-9]*(-[a-z0-9]+)*`, 2 to 32 characters:
letter-leading, digits and hyphens after it, no doubled or trailing hyphen, no dots or underscores. It
also may not parse as a page id (a 32-hex or UUID string), which is what keeps `/p/{root}/{id}` from
being ambiguous with the bare `/p/{id}` permalink.

**The reserved segments.** No root may be named:

- one of Plainbase's own top-level URLs, live or foreseeable - `api`, `assets`, `browse`, `healthz`,
  `p`, `fonts`, the SPA's `admin`, `discussions`, `new` and `review`, and the auth/ops/discovery vocabulary
  (`login`, `search`, `session`, `settings`, `static`, `metrics`, `well-known` and the rest). The
  [full reserved-segment list](../server/crates/plainbase-domain/src/root/reserved_segments.rs)
  includes names reserved for future use.
- anything beginning `pb-` or `plainbase-`, or the bare stems `pb` and `plainbase`;
- a `v` followed by digits and nothing else (`v1`, `v2`, `v10`), which keeps the API-version namespace
  free without enumerating it. `v2beta` and `v1alpha1` are legal names and are NOT reserved.

Corpus vocabulary is not reserved: `guides`, `notes`, `handbook`, `changelog`, `team` are all fine, and
so is `docs`. `main` is different: it is the former primary name frozen into migration-stamped rows, so
it is a reserved segment and cannot be registered as a root. The rule fires wherever a root is registered -
`plainbase.toml`, `DATA_DIR/roots.toml`, and
`plainbase root add`, which refuses before it writes anything (see
[the CLI](#the-cli-and-the-two-files) below). A reserved name already sitting in a config file makes that
config unloadable, so `plainbase root remove` cannot dig you out either: edit the file that declares it.

For example, this command refuses before it writes anything because `main` is reserved as a root name:

```text
$ plainbase root add main /home/me/docs
root add: 'main' is a reserved segment - Plainbase owns that top-level URL, or expects to
```

The URL-name rule above governs the names you give ROOTS, and nothing
else. A directory literally named `main/` inside the primary `docs` root, a `main.md`, and a `slug: main`
are all ordinary content. The directory serves at `/docs/main/...`, while a page named `main` or with
`slug: main` can serve at `/docs/main`; reserving `main` as a root name does not make content named `main` illegal.

## Multiple document roots - the `[roots]` table

A top-level `[roots]` table in `plainbase.toml` declares the server's document directories
([ADR-0011](decisions/0011-multi-root-document-directories.md)). It is **file-only** - there is no
env-var grammar for it (a `plainbase root add/remove/list` CLI manages a second, machine-owned file
instead - see [The CLI and the two files](#the-cli-and-the-two-files) below) - and like every key it
is restart-only.

```toml
[roots.docs]
path = "/home/me/docs" # editable=true, history="auto" by default

[roots.memoria]
path = "/home/me/dev/memoria/.crew" # editable=false, history="off" by default

[roots.notes]
path = "/home/me/notes"
editable = true
```

Per-root keys:

| Key | Meaning | Default (`docs`) | Default (extras) |
|---|---|---|---|
| `backend` | backend for a declared root (`"local"`) | `"local"` | `"local"` |
| `path` | the directory the root serves (**required**, non-blank) | - | - |
| `editable` | Whether the root accepts page edits and creation. Mounted write routes enforce this setting in every auth mode, including `off`, and return 403 `root_not_editable` when this setting blocks a write. In public mode those routes are unmounted and return 404. | `true` | `false` |
| `history` | `off` \| `auto` \| `native` git history mode | `auto` (today's repo auto-detection) | `off` (Plainbase never commits into a repo it does not own) |
| `discussionsEnabled` | discussion topology: false disables access and hides discussion UI for this root; preserves files and history | `true` | `true` |
| `displayName` | optional human-facing label for the root; the root name remains the URL and identity | omitted | omitted |
| `includes` | optional glob patterns selecting files. Omit for the default, or set `[]` to select no files | omitted | omitted |
| `excludes` | list of glob patterns subtracted from the selected files | `[]` | `[]` |
| `folderLabels` | exact NFC-normalized relative folder paths mapped to display labels; labels do not change URLs or `_folder.yaml` | `{}` | `{}` |

Root content filtering is evaluated at boot and applies consistently to scans, filesystem reads and writes, watches,
index publication, durable identity resolution, and search. Patterns use `/` separators, are relative, and cannot
contain `..` segments or backslashes. For includes, `docs/**` selects the subtree while `docs` alone selects only
that exact file-shaped path. Excludes also apply to ancestors, so excluding `docs` removes the entire `docs` subtree.
`includes` and `excludes` apply only to local roots; a synthesized object-backed primary keeps its existing object-store
membership behavior and is not filtered by these keys.
Glob matching covers the whole path: `**/*.md` matches nested Markdown but misses a top-level `a.md`, so select
both shapes when both are intended. Dot-prefixed entries remain hidden unless an include contains the literal
dot-prefixed prefix (for example `.crew/**`; `**/*.md` does not authorize `.crew`). Internally supplied legacy ignore
rules remain additive; there is no live `content.ignore` configuration key in this release.
The top-level `.plainbase/` directory is reserved for authoritative discussion files and is never page content.
Reservation is NFC-normalized and case-insensitive. Includes whose first literal-prefix segment normalizes to
`.plainbase` are refused at config load; wildcard patterns are not all refused, but runtime hiding independently
prevents any include from exposing the collection.
Startup refuses `DATA_DIR` equal to a root, or inside it with reserved `.plainbase` as the first relative segment
after canonical path comparison. Hidden aliased `DATA_DIR`-inside-root nesting is also fatal.
A content root or `CONTENT_DIR` at `DATA_DIR/themes`, in any letter case, also refuses to start.
Other root locations inside `DATA_DIR` remain warning-only.
Advice: Keep roots outside disposable app state.
Traversal is bounded for non-recursive includes: `*.md` and `docs/*.md` prune directories deeper than the matching
file depth from scans, watches, listings and the sidebar, while any pattern containing `**` retains conservative
traversal. Brace alternatives mixing `**` with bounded patterns may traverse more broadly; prefer separate includes
such as `["*.md", "docs/**"]` over `["{*.md,docs/**}"]` when pruning matters. Actual file matching is unchanged.
`_folder.yaml` is metadata only and is read for an admitted folder. The configuration is restart-only.
Quote `folderLabels` keys that contain dots to keep them as one folder name:

```toml
[roots.docs]
path = "/home/me/docs"

[roots.docs.folderLabels]
"v1.2" = "Version 1.2"
```

An excluded file that already has a durable identity is hidden from the published tree and search but its binding is
retained. If the physical file is moved from a hidden path to a visible path, the hidden incumbent is protected and
the visible path receives a fresh identity; the old hidden permalink is not revived. Dirty-page reconciliation keeps
hidden targets journaled without reading or rewriting them. A deletion that happened while a path was hidden is not,
by itself, deletion evidence. Reinclude or restore the path so Plainbase can establish its state. If the deletion was
intentional and the binding remains in `absence_unverified` limbo, stop `serve` and run
`plainbase admin force-retire <root> <id>`; this records the existing explicit operator proof instead of guessing from
the filter change.

Removing a root also hides its durable proposals from list, detail, and actions without deleting or rewriting them;
re-adding the root makes those proposals visible again.

### The ORDER of the block decides SOURCE PRECEDENCE, not permalinks

**A root's rank follows its first appearance in the TOML file. The first root has rank 0.** Two roots may hold two
different pages carrying the same frontmatter `id:` - a copied file, a forked runbook, a page moved
by hand between trees. Under per-root identity BOTH pages KEEP that id: each lives in its own root
and each answers its OWN rooted permalink `/p/{root}/{id}`. Rank no longer decides who "wins" the id - it
decides only SOURCE PRECEDENCE, the order a bare, root-less lookup ranks the candidate roots in.

The bare `/p/{id}` permalink no longer picks a winner. A bare id held by more than one root answers
**300 Multiple Choices**, one `Link: rel="alternate"` per candidate root in rank order, so the caller
disambiguates by naming a root. **Reordering the block therefore reassigns NO permalink:**

```toml
# runbooks appears first in the bare /p/{id} choices.
[roots.runbooks]
path = "/srv/runbooks"

[roots.docs]
path = "/srv/docs"

[roots.archive]
path = "/srv/archive"
```

```toml
# Reordered. docs appears first, and the rooted permalinks are the same.
[roots.docs]
path = "/srv/docs"

[roots.archive]
path = "/srv/archive"

[roots.runbooks]
path = "/srv/runbooks"
```

**Nothing refuses and nothing warns**, and nothing needs to: a shared id is no longer a contest. Both
orders are valid topologies; a re-rank changes only the order a bare `/p/{id}` lists its candidate roots,
never which page any rooted permalink opens. Still, the order is worth keeping deliberate - it is the
tie-break every bare lookup reads.

Two consequences of declaration order follow.

- **`docs` ranks where it first appears.** In converted config, the converter emits the original
  effective order, including the alphabetical tie-break for legacy declarations on the same line.
  Here `zeta` ranks ahead of `docs`:

  ```toml
  [roots.zeta]
  path = "/srv/zeta"

  [roots.docs]
  path = "/srv/docs"
  ```

- **`roots.toml` (the CLI's file) always ranks after the `[roots]` table in `plainbase.toml`**, and `plainbase root
  add` **appends**, so a newly added root ranks last. There is NO rename operation: an extra root's name
  is IMMUTABLE, because it is part of every permalink into it, so Plainbase ships no `root rename`/`mv`.

  Moving a managed root declaration from `DATA_DIR/roots.toml` into `plainbase.toml` changes its registry rank because
  the hand-written block is ordered before the managed roots. That may change SOURCE precedence and bare-id candidate
  ordering, but it does not change rooted page identity or rooted permalink paths.

  > **Root rename/mv rots rooted citations.** A root's name is part of every permalink into it
  > (`/p/{root}/{id}`), so removing and re-adding a root under a different name, or `mv`-ing files
  > between root directories outside Plainbase, breaks the citations that named the old root. After the
  > old name is removed it is UNREGISTERED, so `/p/{old}/{id}` answers **404** (an unregistered root is
  > not found; the server never invents a page for a name it no longer knows). A rooted permalink answers
  > **410** with a `Link: rel="alternate"` hint only while the old root remains REGISTERED and has a
  > tombstone for that id.

Rank is also why `DATA_DIR/plainbase.toml` and `DATA_DIR/roots.toml` are worth backing up: they are
the only record of the order (see
[operating-plainbase.md](operating-plainbase.md#losing-data_dir-what-recovers-and-what-doesnt)).

### `history` on an extra root: `native` or `off`, never `auto`

`auto` on an EXTRA root is a **boot error**. Auto detects a repository and may `git init` one - which
is exactly what Plainbase must not do in a tree it does not own. An extra root either CLAIMS an
existing repository explicitly (`history = "native"`) or records no history (`off`).

A `native` root is strictly guarded at boot, and the guard **refuses to start** rather than degrade:
Plainbase will not commit into a **linked worktree**, a **submodule**, or a repository rooted at a
SURROUNDING checkout. In all three cases `git -C <root>` succeeds quietly against a repository that
is not this root's, and you would find out when an unrelated branch had Plainbase commits on it. It
also never `git init`s a claimed root: a missing `.git` there is reported, not created.

For `docs`, `history` and the `git.enabled` tri-state are two knobs on one thing. `auto` (the
default, and what every config without a `[roots]` table produces) is compatible with either
`git.enabled` value. Setting them to CONTRADICT (`history = "native"` with `git.enabled = false`, or
`history = "off"` with `git.enabled = true`) is a boot error naming both keys - never a silent winner.
[Public mode](#public-read-only-mode) forces `history = "off"` before this check, so there
`git.enabled = true` is refused as a public-mode conflict and `history = "native"` with
`git.enabled = false` is accepted with history off.

Validation and startup behavior (config faults are actionable `serve:` refusals; unavailable paths are warnings plus 503):

- an explicit `[roots]` table must declare `docs` as the primary root.
- names are lowercase slugs (`[a-z][a-z0-9]*(-[a-z0-9]+)*`, 2-32 chars), may **not** be page-id-shaped
  (a 32-hex string a page id could parse), and may not take a reserved segment (`api`, `assets`, `new`,
  the `pb-`/`plainbase-` prefixes, the `v[0-9]+` version shape, and the rest of the list). Each is a boot
  **refusal**; the full rule is in
  [Root names are top-level URL segments](#root-names-are-top-level-url-segments) above;
- `docs`'s path is checked at startup. If it is missing or not **readable and searchable** (`r-x`),
  `serve` marks `docs` unavailable and starts with 503 responses for that root until the path is restored
  and the server is restarted. The same rule applies to `CONTENT_DIR` when there is no `[roots]` table:
  it is the `docs` root. Public mode refuses to bind instead when the resulting index has no pages;
- a missing/unreadable extra path is a startup **warning**, never a boot error - the root serves 503
  until it is restored AND the server is restarted;
- `history = "auto"` on an extra root is refused (see above);
- no two roots may resolve to the same directory (symlinks are resolved for this check), no root may
  nest inside another; `DATA_DIR` equality, reserved collection placement and hidden aliased nesting are refused
  as described above; a root at `DATA_DIR/themes`, in any letter case, is also refused, while other root
  locations inside `DATA_DIR` remain warning-only;
- `[roots]` cannot be combined with `storage.backend=object` in this release - object deployments
  keep the plain `CONTENT_DIR`-less config shape.

When a `[roots]` table is present, an explicitly set `CONTENT_DIR`/`contentDir` is **ignored** with
a startup warning: `roots.docs.path` is the primary directory.

### The CLI and the two files

```
plainbase root add <name> <path> [--editable] [--history off|native]
plainbase root remove <name>
plainbase root list
```

Exit codes: `0` success, `1` runtime failure, `2` usage error (the same convention as
`reindex`/`adopt`, [operating-plainbase.md](operating-plainbase.md#manual-reindex-the-two-paths)).

**Two files, one merge, one owner each:**

- `plainbase.toml`'s `[roots]` table is yours, by hand. `plainbase root` never opens it for
  writing - not a best-effort round-trip, an absence of code. Comments, formatting, key order and
  every hand-written value survive by construction.
- `DATA_DIR/roots.toml` is the CLI's. Every successful `add`, and every `remove` that leaves a managed survivor,
  **rewrites it in full**. Do not hand-edit it - a hand edit is lost on the next `add`/`remove`.
- At boot the two files **merge**. A root name declared in both is a **boot error** naming the
  file - never a silent winner, never a merge of the two declarations.
- **`docs` is never CLI-managed.** `plainbase root add docs` and `plainbase root remove docs` are
  usage errors (exit 2), and `roots.toml` declaring `docs` is a boot error. The primary path comes from a hand-written `[roots]` table in `plainbase.toml`, or from `CONTENT_DIR` when there is none.
- **Restart to apply.** `root add`/`remove` edit a file; they do not talk to a running server, and the
  server does not hot-reload topology. Nothing changes until the next restart.

The root CLI has no flags for `discussionsEnabled`, `displayName`, `includes`, `excludes`, or `folderLabels`. To add those settings to an
existing managed root, stop `serve` and record the full root declaration, including `editable` and
`history`. Run `plainbase root remove <name>`, then add the complete declaration and the new settings
to `plainbase.toml` before restarting. If the root has a per-root direct-commit grant,
set that entry aside before removal and restore it with the new root declaration. Declare the required `docs` root there as well when using an
explicit `[roots]` table. Do not hand-edit `roots.toml`, and do not leave the same root name in both files: removal
preserves its durable bindings, while duplicate declarations make startup refuse.

`root add` refuses outright (an error message, not a silent skip) on:

- **a reserved segment** - Plainbase owns a set of top-level URLs for its own surfaces (`api`,
  `assets`, `browse`, `healthz`, `p`, `admin`, `discussions`, `new`, `review` and the like), plus the `pb-` and
  `plainbase-` prefixes and any `v` followed only by digits. No root may take one. The refusal names
  the word, and it is exit 2 - a bad argument, refused before anything is locked or read.
- **root overlap** - the new path may not equal, contain or sit inside another configured root.
- **unsafe `DATA_DIR` placement** - the new path may not equal `DATA_DIR`. `DATA_DIR` inside the root
  is refused when its canonical first relative segment is reserved `.plainbase` (NFC-normalized,
  case-insensitive), or when aliases hide the nesting.
- **a duplicate declaration** - the name is already in `roots.toml` or in the `[roots]` table in `plainbase.toml`.
- **object mode** - `[roots]` cannot be combined with `storage.backend=object` in this release, so
  there is no local tree for a root to add.
- **`--history auto`** - an extra root accepts only `off` or `native`; `auto` is always a boot error
  on an extra (it can `git init` a repository Plainbase does not own), so the CLI refuses it up front
  too.
- **an empty path** - `plainbase root add docs "$DOCS_DIR"` with `DOCS_DIR` unset is a usage error
  (exit 2), never a root pointing at the process's working directory.

It does **not** refuse a path that is not there: an extra root may legitimately be a volume that is
not mounted yet (the server marks it unavailable and serves 503 for it until it is restored and the
server restarted). The CLI prints the same warning `serve` prints, and exits 0 - so a typo'd path is
visible, not silent.

`plainbase root add` refuses a root at `DATA_DIR/themes`, in any letter case.
Other root locations inside `DATA_DIR` remain warning-only: the CLI prints the same warning as `serve`
and permits the addition.
Advice: Move the root outside disposable app state; a `DATA_DIR` wipe would take its content too.

`--editable` defaults to `false` for an extra root; `--history` defaults to `off`.

Removing the **last** managed root leaves the topology declared in `plainbase.toml`, with the
synthesized `docs` root from `CONTENT_DIR` when no primary is declared there. The CLI removes
`roots.toml` if there is no legacy `roots.conf`. If `roots.conf` remains, the CLI keeps an empty
`[roots]` table in `roots.toml` so the loader can still ignore the old file.

Any entry named `roots.conf.bak`, including a directory or symlink, makes last-root removal refuse
with exit `1`. Inspect and resolve that legacy backup before retrying. The CLI writes `roots.toml`
by atomic replacement. See [root configuration and recovery](operating-plainbase.md#adding-or-removing-a-root-a-config-edit-plus-a-restart).

`root list` prints, per root: name, path, `editable`, `history`, **provenance**
(`plainbase.toml` / `roots.toml` / `CONTENT_DIR`), and whether the path is a readable directory
**right now**. It does not report live serving state - a separate process cannot know what a running
server has marked unavailable in memory - so it points at `GET /healthz` for that instead (see
[When a root is not there](#when-a-root-is-not-there) above).

## Per-root agent direct-commit globs

`auth.agentDirectCommit` is the agent **privilege gate**: a COMMIT-mode agent writing inside a glob
lands its change UNREVIEWED; outside one it degrades to a proposal for a human.

```toml
[auth.agentDirectCommit]
globs = ["notes/**", "archive:2024/**"] # docs only

[auth.agentDirectCommit.roots]
archive = ["2024/**"]
handbook = ["**"]
```

**The existing `globs` key is docs-scoped and always will be**, and neither it nor its env var
(`PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS`) changes meaning when you add roots. That is why per-root
globs are a structured block rather than a `<root>:<pattern>` prefix: a colon is a legal directory
name character AND a legal glob character, so an in-string grammar would silently RETARGET an
operator's existing `archive:2024/**` pattern the day they added a root named `archive` - revoking it
in docs and granting it, unasked, inside the new root. **No config that authorizes something today
authorizes anything different after an upgrade.**

Rules:

- every key in the block must name a **configured** root (an unknown or malformed name refuses at boot);
- docs's list has exactly ONE key. Declaring `roots.docs` alongside `globs` or the env var is a boot
  error naming both - Plainbase will not guess, because a union would silently widen what an agent may
  commit unreviewed and a winner would silently drop an authorization you wrote;
- there is no env form for the block (extra roots are file-only by construction);
- a glob on a root with `editable = false` can authorize nothing - the editable gate denies first - so
  it emits a startup warning naming the root.

## When a root is not there

The primary root is `docs`, but a missing or unreadable root is not a server-boot refusal. `serve` marks
the root unavailable, logs the following warning, and starts, except that public mode refuses to bind
when the resulting index has no pages. Mounted root-dependent API, agent, asset, and write
surfaces (public mode mounts no agent or write routes) answer 503 until the path is restored and the server is restarted. Browser navigation is the
deliberate exception: it serves the SPA shell with 200 so the client can render its own outage UI:

```
root 'docs' is not available at /srv/docs: it will serve 503 until the path is restored and the server restarted (its pages, aliases and checkpoints are left untouched)
```

The same behavior applies to an extra root. A config that declares `main` is a different failure: `main`
is a reserved root-registration segment and the config refuses before any root path is checked. Offline
commands such as `reindex` and `adopt` have their own fail-closed path checks, but `serve` keeps the
unavailable-root behavior above.

Everything below applies to **all** configured roots.

A configured root that is missing at boot, or whose directory vanishes while the server runs, is marked
**unavailable** and:

- mounted root-dependent API, agent, asset, and write surfaces (public mode mounts no agent or write
  routes) answer **503 `root_unavailable`** with a `Retry-After`,
  **never a 404**. Browser navigation is the deliberate exception: it serves the SPA shell with **200** so
  the client can render its outage UI. A 404 is a miss in the requested visible scope; a root pin narrows that
  scope, and hidden or excluded content can also be 404. Do not infer physical deletion or erase historical
  citations/provenance. A 503 leaves availability unresolved: keep citations/provenance and retry after recovery or
  convergence for reads. Root rejection before entry into the operation leaves no write; late discussion failures can
  follow persistence, so inspect the outcome before resubmitting. Shutdown admission is a
  separate 503, `server_shutting_down`, with no `Retry-After` promise (see [the agent error table](connect-your-agent.md#4-roots-what-a-page-lives-under-and-what-its-errors-mean));
- **root loss grants no new retirement or purge authority.** Live/unretired pages and their `id_map`, `url_alias`,
  `page_checkpoint` and `dirty_page` rows are retained; last-good page sections are carried where available. A
  previously committed retired-and-unbound identity may still be cleaned from derived search during recovery;
- it still appears in `GET /api/v1/tree` with `"available": false` and an EMPTY subtree (never a stale
  listing), and in `GET /healthz` with a cause (`missing_at_boot` | `vanished` | `watcher_failed`);
- search results from it are dropped;
- a mid-run disappearance is detected **within 5 seconds even if the root is completely idle** - each
  available root's watcher probes its own directory on that interval, so a silent unmount or a renamed
  directory (neither of which raises a file event) is caught without any traffic to trip it.

**Unavailability is sticky until restart.** Restoring the directory does not bring the root back on
its own: a vanished root's scan and identity state cannot be trusted afterwards. Restore the path,
then restart the server.

## `auth.mode` - the three modes

- **`off`** - no login, no auth. Loopback-dev only for writable installs, and despite being the
  "no auth" mode it is still subject to the fail-closed bind guard. A
  non-loopback `off` bind is refused unless a trusted proxy or `PLAINBASE_INSECURE_HTTP` override
  is present, because `off` is the **most dangerous** mode if it ever reached a public interface.
- **`builtin`** - password login; Plainbase manages its own users and sessions.
- **`proxy`** - a trusted reverse proxy asserts identity. This mode **requires both** a
  trusted-proxy CIDR (`PLAINBASE_TRUSTED_PROXY`) and `PLAINBASE_PROXY_SECRET`, or the bind guard
  refuses to start at all. See
  [`deploy/reverse-proxy-sso.md`](deploy/reverse-proxy-sso.md) for a worked deployment (Caddy +
  oauth2-proxy).

## Public read-only mode

Set `PLAINBASE_PUBLIC=1` in the environment or `public = true` in `DATA_DIR/plainbase.toml`.
Restart Plainbase to apply it.
Public mode sets `editable = false`, `discussionsEnabled = false`, and `history = "off"` for every
root, including the automatically configured `docs` root. Page reads carry no Git commit. For each
forced root field, configuration provenance records the effective value and keeps the original
source (`plainbase.toml` or `roots.toml` for a supplied field, or the default for an omitted field).

Public mode requires `auth.mode=off` and local storage. Configuration loading refuses `builtin`
or `proxy` authentication, object storage, and `git.enabled=true`. `serve` refuses to bind if the
initial index contains no pages. `plainbase root add` and `plainbase root remove` refuse to change
managed roots.

Plainbase serves page reads, the tree, search, the reader UI and its assets, content assets
(`/assets/{root}/{path}`, the indexed non-page files under a root), health checks (`/healthz`),
permalinks (`/p/`), browse routes (`/browse/`), and theme assets (`/_plainbase/`). Page reads return
the complete Markdown source, frontmatter included. Everything indexed under a root, including
frontmatter and non-page files, is public. Page and asset
writes, `/new`, `validate-links`, proposals (`/api/v1/changes`) and review (`/review`), discussions,
MCP, history, preview, admin, authentication, session and setup routes return HTTP 404. All
requests are anonymous. Plainbase ignores credentials, including cookies and bearer tokens.
A public boot leaves interrupted-save and applying-proposal recovery for the next writable boot.

A non-loopback bind still requires trusted-proxy CIDRs (`PLAINBASE_TRUSTED_PROXY`) or
`PLAINBASE_INSECURE_HTTP=1`. Configure rate limiting at the reverse proxy.

Before deploying, run `plainbase adopt --write-ids` to save page IDs in the Markdown files so
permalinks survive a fresh `DATA_DIR`.

## Discussions support and authorship

This table applies when the discussion routes are mounted; in public read-only mode they return `404`.

| Root configuration | Lists and root-pinned detail | Preview and mutations |
|---|---|---|
| Editable local root, enabled | Available | Subject to principal policy |
| Editable local root, disabled | `200`, `discussions_available=false`, `reason="disabled_by_config"` | `403 discussions_disabled` |
| Read-only root | `200`, `discussions_available=false`, `reason="read_only_root"` | Refused with `root_not_editable` |
| Synthesized editable object primary | `200`, `discussions_available=false`, `reason="object_storage"` | Refused with `discussions_unsupported` |

Unpinned discussion-ID lookup scans only enabled editable local roots. An ID present only in an unsupported
root returns `404 discussion_not_found` unless another eligible root has an uncertain claim; pin that
root for disabled detail or an ID mutation's topology refusal. Read-only refusal takes precedence when
both restrictions apply. Local defaults stay `editable=true`, `history=auto` for `docs`, and
`editable=false`, `history=off` for extra roots. Discussion watcher coverage requires enabled editable local
roots available at boot. Added roots need restart before discussion watcher/index coverage; a root
missing at boot also needs restoration and restart for watcher coverage. Object-mode Discussions remain deferred.

### Per-root discussion access

Discussions default to enabled. Set `discussionsEnabled = false` in the root's declaring `plainbase.toml`, then restart the
server and reload browser tabs:

```toml
[roots.docs]
path = "/home/me/docs"

[roots.project]
path = "/home/me/project"
editable = true
history = "off"
discussionsEnabled = false
```

An explicit `[roots]` table must include the primary `docs` declaration.
For a CLI-managed root, use the move-to-declaring-file procedure above. Use `plainbase.toml` for hand-edited settings. The CLI owns `roots.toml`. Use a TOML boolean (`true` or `false`).

Explicit configured roots are local-only in this release. The synthesized object primary remains default-on; this setting
is not a way to configure object roots. The flag grants no permission, including in auth mode `off`. Authentication precedes
topology checks; read-only and object-backend refusal precede configured-disable refusal.

Disabled-root discussion files, comments, IDs and Git history remain intact. Page browsing, search, editing, proposals and
content watching continue under their existing rules. No discussion claim lookup, store access, reparse or discussion watcher
runs for a disabled root. The global derived database can still be truncated/rebuilt at boot. An unpinned ID held only in
disabled roots returns `404 discussion_not_found` for a permitted caller; a valid pin gives the known-root topology outcome.
ID mutations retain their ordinary policy/audit ordering, so a permitted missing-ID request can have one allowed null-root
audit decision followed by 404, with no mutation. Reads and preview do not audit.

Remove the setting or change it to true, restart the server, then reload browser tabs to re-enable. Boot reparses the preserved
files and restores access. The root registry is immutable for each server run; existing tabs can retain cached availability
until reloaded. Availability changes require this restart/reload workflow, not a live browser transition.
Back up every root's authoritative files regardless of this flag. There is no runtime hot reload, global switch or CLI settings flag.

The name `discussions` is reserved. Rename any old root using that name in its declaring file
before starting. The root CLI cannot load a configuration that declares a reserved name.

With enforced auth, humans can read, start and reply. Every human role, including ADMIN, may edit or
retract only its own comments. VIEWER may resolve/reopen/reattach only discussions it started;
EDITOR/ADMIN may do so for others. Only ADMIN may purge. Agent `READ_ONLY` permits reads and preview;
`PROPOSE`/`COMMIT` directly start/reply, edit/retract their own comments and resolve/reopen any discussion,
independently of page proposal fallback and direct-commit globs. Agents cannot reattach or purge.

Uncredentialed `auth.mode=off` uses one shared Anonymous identity (label `anonymous`) with ownership bypass
and local lifecycle actions including purge, not private per-person authorship. Agent bearers still
authenticate and retain their live token restrictions in off mode; an invalid Plainbase bearer is
refused there. Off/proxy mode does not derive builtin human identity from a leftover session cookie.
Author labels and kinds are server-derived snapshots, not client-supplied fields.

Discussion limits are fixed. The existing `maxWriteBodyBytes` setting can
further constrain JSON envelopes. See [the authoritative limits table](http-agent-workflow.md#discussion-limits)
and [operator recovery](operating-plainbase.md#discussions).

## Themes

`theme.light` and `theme.dark` select a CSS definition or a Tinted Base16 or Base24 scheme (`.yaml` or `.yml`).
Files may sit directly in `DATA_DIR` or directly in `DATA_DIR/themes`.
The optional `custom.css` adds partial overrides.
Put the selections in `DATA_DIR/plainbase.toml`:

```toml
[theme]
light = "paper.css"
dark = "themes/dracula.yaml"
```

These names select `DATA_DIR/paper.css` and `DATA_DIR/themes/dracula.yaml`.
A name must match `(themes/)?[A-Za-z0-9][A-Za-z0-9_-]{0,63}\.(css|yaml|yml)`: the optional `themes/`
prefix and suffix must be lowercase, and no other directory or path form is accepted.
`custom.css` and `themes/custom.css` are reserved, case-insensitively.
A top-level dotted key such as `theme.light = "paper.css"` belongs before the first table header.
If `[theme]` already exists, edit that table.
You can set only one mode, leaving the other bundled, or select the same CSS file for both modes.
A scheme with a declared variant works only in its matching mode; a scheme without a variant works in either.
An absent or empty `[theme]` table uses both bundled definitions silently; unknown keys in that table are ignored.

The same table can declare named pairs and give a root one of them:

```toml
[theme.named.paper]
light = "paper-light.css"
dark = "themes/paper-dark.yaml"

[theme.roots]
handbook = "paper"
```

Each `[theme.named.<name>]` table takes the same `light` and `dark` keys and file names as `[theme]`.
A missing or rejected side uses the bundled definition for that mode, not the `[theme]` selection, and unknown
keys are ignored. Pairs keep their order in the file.
A theme name is a lowercase slug `[a-z][a-z0-9]*(-[a-z0-9]+)*` of 2 to 32 characters; `default`, `light` and
`dark` are reserved.
Each `[theme.roots]` key is a configured root, including one added with `plainbase root add`, and its value is the
name of a pair declared under `theme.named` or of a [shipped pair](theming.md#shipped-themes).
A pair declared with a shipped pair's name replaces that shipped pair.
Every declared and shipped pair is also offered to every reader, on every root, in the header's theme menu (see
[per-root themes](theming.md#per-root-themes)).

The selections come from the operator file, not managed `roots.toml`, and have no dedicated
environment settings. The fixed `DATA_DIR/custom.css` needs no setting and applies in both modes.

Advice: Scope each CSS definition with its mode's selector: `:where(:root:not([data-theme="dark"]))`
for light and `:where(:root[data-theme="dark"])` for dark. All four theme stylesheets load in both
modes, so an unscoped `:root` rule in a light definition also applies in dark mode.
Converted schemes are scoped to the selected mode automatically.

An invalid selection value logs one startup warning naming the key and uses the bundled definition
for that mode; a valid selection for the other mode is retained. Submitted paths and URLs are not
echoed in the warning. Malformed TOML refuses `serve` configuration loading.
A bad pair name, a pair or `theme.roots` value of the wrong type, or a `theme.roots` entry for an unconfigured
root or for a pair that is neither declared nor shipped also logs one warning and ignores that entry; a `theme.named`
or `theme.roots` that is not a table is ignored whole. A key that is not shaped like a theme or root name is reported
as `theme.named` or `theme.roots` without its text.

Restart Plainbase after changing a selection.
Selected files and `custom.css` are read again for each GET request to their stylesheet endpoints;
schemes are converted again, so reload the page after editing file contents.

If Plainbase cannot read or convert a selected file, that mode serves the bundled definition.
For a `themes/` selection, a symbolic link or non-directory at `DATA_DIR/themes` causes fallback as `NOT_REGULAR`.
If it cannot read `custom.css`, the override is an empty sheet. A `custom.css` that is missing, empty or only whitespace
(space, tab, line feed, form feed or carriage return), with or without a leading byte order mark, is
silent. Read and conversion failures share a limit of at most one warning per 60 seconds.
Scheme warnings name the setting, file name and reason, with a line number when known; they never include a value or file content.
See the [theming guide](theming.md) for the input contract, scheme failure reasons, rejected forms and examples.

<a id="heap-size-native-binary---not-an-env-var"></a>

## Process memory

Size the service or container from measured startup and serving memory on a representative corpus.
See [object-store sizing](deploy/object-storage.md#container-trust-and-memory) for hydration considerations.

## Meilisearch is not a config key

Plainbase uses embedded SQLite FTS5. The commented `SEARCH_ENGINE` and `MEILI_URL` settings in the
repository Compose file are reserved for a future integration. See [When to upgrade to Meilisearch](operating-plainbase.md#when-to-upgrade-to-meilisearch).
