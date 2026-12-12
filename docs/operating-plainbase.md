# Operating Plainbase

Operator notes for running Plainbase in production and on a dev box. This document covers search
freshness, the manual-reindex paths, the filesystem-native virtue, adopting an existing repo,
backups and disaster recovery, startup performance, and known limitations.

For **single-sign-on behind a reverse proxy** (`auth.mode=proxy`), see
[`deploy/reverse-proxy-sso.md`](deploy/reverse-proxy-sso.md) and the standalone Caddy + oauth2-proxy
reference stack under `deploy/proxy/`.

## Bind and proxy address safety

The bind guard and proxy trust checks accept numeric address literals only. IPv4 must use four ASCII
decimal octets without abbreviation or leading-zero ambiguity; IPv4 zones are rejected, while IPv6 may carry
a zone, which is removed before classification. Host ports are validated as ASCII decimal `0`–`65535`, with bracketed IPv6
syntax for a port-bearing value. Case-insensitive, unbracketed `localhost` and `ip6-localhost` remain supported aliases for
loopback bind/remote checks, but bracketed aliases and arbitrary hostnames are not loopback evidence.

`PLAINBASE_TRUSTED_PROXY` must contain valid numeric CIDRs. Plainbase refuses startup with an error
naming that variable when an entry is malformed. The guard performs no hostname lookup, so a DNS name
cannot turn a bind or socket peer into a trusted address; put a proxy's numeric CIDR in configuration.

## Upgrading to 0.8 and rolling back

Plainbase 0.8 replaces the Kotlin server with a Rust executable. For a JAR-based deployment,
switch to a supported platform executable or the Linux container image. Rollback means running your
previous 0.7.x release (`0.7.0` for this cutover) on the **same** `DATA_DIR` with the same content
locations. The application database, `plainbase.db`, stays at schema 18. The previous release can open it and accepts agent
tokens minted under 0.8. Both releases rebuild the derived `search.db` and `discussions.db` on
startup. Keep `plainbase.db` and the authoritative content. This rollback procedure assumes that
the previous release already uses schema 18.

Before stopping 0.7.x for the upgrade, confirm the prepared 0.8 binary with `plainbase --version`
or the prepared image with `docker run --rm <image> --version`. Check that it prints the intended
release or release candidate. The image can report its version without mounting your state volume.

If the server is running, record its version from `/healthz`. For every switch, close normal
traffic, pause automatic restarts and offline writers, then stop the server. Both releases
coordinate on the same `plainbase.lock` and `roots.lock` files within one state directory. Leave
these markers in place and keep other instances off the same content and bucket during the switch.

Before starting either version, compare its effective state, auth, root and storage settings with
what you intend to use. Check the service environment and launch directory as well as the files.
An environment-only change can redirect content or override the auth mode.

### Upgrade from 0.7.x

1. Make a private backup of the complete stopped `DATA_DIR`, including the legacy `.conf` files
   and any `roots.conf.bak`. Back up external files they depend on, including symlink and HOCON
   include targets. Save the 0.7 launcher or pinned image, Compose files if used, JVM options and
   any private Java truststore settings and files. Preserve the service configuration, the
   environment or secret sources it uses, and any MCP client settings and builtin auth scripts.
   Back up every authoritative [content location](#backups) and record the effective state path,
   launch directory, auth mode, roots and storage settings. For Compose, use the existing project
   and the same state volume at `/data`. See [identify the Compose mounts](#identify-the-compose-mounts).
2. Convert any `plainbase.conf` or `roots.conf` **before the first 0.8 start**. Run the converter on
   the selected offline state directory. From a checkout, replace the example path with the state
   directory.

   ```sh
   uv run scripts/convert-config.py /absolute/path/to/state --dry-run
   uv run scripts/convert-config.py /absolute/path/to/state
   ```

   With release downloads, use `uv run ./plainbase-convert-config.py /absolute/path/to/state`
   with the same optional `--dry-run`. The script needs uv, Python 3.11 or later and its pinned
   `tomli-w` dependency. Prepare the dependency cache or maintenance environment ahead of time
   if it has no network access.
   For a bind mount, run it against the host state path. For a named volume, use a maintenance
   container with uv. Mount the same volume at `/data` and the release or checkout converter at
   `/converter/plainbase-convert-config.py`. Run `uv run /converter/plainbase-convert-config.py /data --dry-run`
   there, then rerun without `--dry-run` to write. See [converter refusals](#what-the-converter-refuses).
   If the installation uses only environment variables and has no legacy config or roots backup to
   recover, skip conversion.
3. Review the generated `plainbase.toml` and `roots.toml` against the effective 0.7 settings.
   If you converted in a private copy or wrote TOML separately, copy each reviewed file into the
   active `DATA_DIR`. For a named volume, put the files in `/data` in the maintenance container
   that mounts that volume. Confirm the 0.8 service user can read each installed TOML file. Keep
   the original `.conf` files for rollback.
4. [Prepare and start 0.8](#prepare-and-start-08) with the recorded state and content. Then
   [select the 0.8 client settings, verify and reopen traffic](#verify-each-switch).

### Identify the Compose mounts

From the original Compose project, get the existing Plainbase container ID, even if the container
is stopped. Use the same project name, Compose files and environment file you normally use:

```sh
docker compose ps --all --quiet plainbase
```

List its mounts. Replace the sample container ID with the result above.

```sh
docker inspect --format '{{range .Mounts}}{{println .Destination .Type .Name .Source}}{{end}}' CONTAINER_ID
```

For `/data` on a named volume, record the exact volume name and use it in both the maintenance
container and the restarted service. Compose can create a different volume when the project name
changes. For `/data` on a bind mount, use the reported source directory as the converter's state path.
Before starting the replacement, compare `/data`, `/content` and any extra-root mounts against
its rendered `docker compose config`. Review the output privately because it can contain secrets.
If Compose normally restarts the service, use a temporary override with `restart: "no"` on the
`plainbase` service while verifying the replacement.

### Prepare and start 0.8

Remove JVM launcher options such as `-Xmx`, `-XX:` and `PLAINBASE_OPTS` from the 0.8 launch and use
the [logging environment variables](#operational-logs-and-one-shot-command-output). For a private
bucket CA previously configured in a Java truststore, configure the
[system trust store](deploy/object-storage.md#container-trust-and-memory) used by 0.8.

1. Prepare the target executable or image with the intended service settings.

   - **Native binary:** Select the 0.8 executable for your platform and set its executable bit if
     needed. Use it in your service launcher.
   - **Compose with the published image:** Use the digest from the 0.8 release Compose asset in your
     service definition. Pull it with `docker compose pull plainbase`.
   - **Compose from a checkout:** From the 0.8 checkout, stage the binary and build the image.
     Staging requires mise and Docker. Use BuildKit and Compose v2.

     ```sh
     bash scripts/ci/stage-docker-binary.sh amd64
     export DOCKER_DEFAULT_PLATFORM=linux/amd64
     docker compose build plainbase
     ```

     For arm64, use `arm64` and `linux/arm64` together. If the service declares `platform:`, match
     it to the staged binary as well. Keep the selected platform for the commands below and restage
     if the source changes before building again.

2. With the server still stopped, check [Docker run identity and permissions](#docker-run-identity)
   for a container deployment. Run the 0.8 executable's `plainbase paths --json` and
   `plainbase root list` as the service user with its launch directory, environment and active
   `DATA_DIR`. For Compose, run these against the prepared service definition.

   ```sh
   docker compose run --rm --no-deps plainbase paths --json
   docker compose run --rm --no-deps plainbase root list
   ```

   Confirm the selected state and config paths and the effective root list before continuing.
3. Start the native service with the prepared launcher (`plainbase serve` for a direct launch), or
   start the prepared Compose service with `docker compose up --detach --no-build plainbase`.

### Docker run identity

The 0.8 image starts its entrypoint as root and runs the server as a non-root user. When `/content`
has a non-root owner, the entrypoint uses the directory's UID and GID. Otherwise it uses the
image's `plainbase` account (`10001:10001`). Set `PLAINBASE_UID` or `PLAINBASE_GID` to override
either part with a nonzero numeric ID. The server's `HOME` is `/data`.

On the first launch against a root-owned 0.7 `/data` volume, the entrypoint changes the state
files and the volume directory to the chosen UID and GID. Later launches skip this work when
the volume directory already has those IDs. Ownership changes happen before the application lock.
Stop the server and offline writers before any launch that can change ownership, including
one-shot Compose commands and launches with different IDs. Use the service mounts and identity
settings for one-shot commands. If the directory already matches but contains files still owned
by root, correct those files while the service is stopped. This can happen with an existing state
bind mount or after a rollback to 0.7.

The entrypoint leaves `/content` ownership and permissions alone. When starting as root, it
warns and continues if the selected UID and GID cannot write there. For edits, grant the
selected identity write access, or match `PLAINBASE_UID` and `PLAINBASE_GID` to a non-root
content owner that already has access. For a read-only
deployment, mount the content read-only. The old root server could leave files readable only
by root, including after an API edit. Grant the new identity read access to all pages and
traverse access to the directories before upgrading. For writes, check the ownership and
permissions of nested page directories and `.plainbase/discussions/` on the host. An unreadable
page can prevent a root's initial scan. For Git-backed content, the service user must also own
the repository for Git to accept it. If you serve a root without Git history, set `history = "off"`
in its root config.
Keep state and content on separate mounts with no shared files via hard links or nested mounts.
Provision permissions separately for nondefault state and content paths and keep `/data`
writable for `HOME`.

To choose the process identity directly, set Compose `user:` or Docker `--user` to a non-root
user. The entrypoint runs the server as that identity and requires `/data` to be writable
by it. Chown the volume before starting, or set `PLAINBASE_UID` and `PLAINBASE_GID` to those IDs
and start once without `user:` or `--user` so the image can fix ownership.

### What the converter refuses

The converter reads the legacy files and writes the corresponding TOML alongside them. It leaves
the `.conf` files and the database intact. A dry run prints the converted values instead of writing
anything. Treat that output as private because legacy settings can contain a proxy secret.

- A missing state directory, no legacy config input, an unreadable or non-regular input, invalid
  UTF-8, malformed HOCON, or settings whose types cannot be converted. Inspect the reported file
  and line or setting before retrying.
- HOCON includes and substitutions that depend on the environment, other files, or an unresolved,
  cyclic, object or list value. Resolvable same-file scalar substitutions can be converted.
  Unsupported key syntax and ambiguous `+=` expressions also refuse. To retry, flatten includes
  and resolve substitutions in a private copy of the legacy config, or write the equivalent TOML
  directly. Preserve the original `.conf` files for rollback. Apply any settings you move to the
  environment in the service configuration.
- A regular `roots.conf.bak` with no `roots.conf`. Inspect the backup and restore it as `roots.conf`
  before converting, so a missing managed-root file cannot silently drop roots.
- Existing TOML. Review and move it out of the way before regenerating. If both legacy inputs
  exist and a previous conversion published only one output, the converter can write the missing
  file when the existing output is a regular file and matches the conversion byte for byte.
  Publication requires an atomic no-replace rename. A platform or filesystem that cannot perform
  it fails the write to protect existing files.

Review the converted settings against the original effective configuration. The converter only
emits recognized settings. It does not reproduce source comments or the structure of the old file.

### Roll back to 0.7.x, then return to 0.8

1. Close traffic, pause automatic restarts and offline writers, and stop 0.8. Save its launcher,
   environment, OS trust and client settings for the return. Rust uses TOML and leaves the `.conf`
   files intact. Kotlin reads the `.conf` files. Before starting 0.7.x,
   translate any TOML-only changes you want to keep back into HOCON in `plainbase.conf` and `roots.conf`.
   Reconcile the auth mode, roots (including any removals), backend, plus the bucket and prefix or the
   local paths. Check the service environment for overrides and use the intended content locations.
2. While no server is running, remove a stale `tmp/history.bundle.lock` from the state directory
   if interrupted Rust history-bundle work left it behind. The previous release can still serve
   pages with that file present, but its Git bundle creation and uploads are blocked.
3. Restore the saved 0.7 launcher and, for a JVM deployment, its JVM options and private Java
   truststore settings and mounts. For Compose, restore the saved project settings and check the
   [mounts](#identify-the-compose-mounts) before starting.

   The 0.7 Docker image runs as root by default and can read the state and content owned by
   the 0.8 service user. Keep the same `/data` volume. If you changed the ownership of a local
   Git root for 0.8, restore its previous ownership before starting 0.7. For object storage
   with Git history enabled, restore ownership of the offline `/data` volume and its files to
   `0:0`. Git requires the 0.7 root process to own the repository under `/data/mirror`. A default
   0.8 start will migrate the volume to the selected non-root identity again.

   - **Native binary or JAR:** Start the saved 0.7 launcher on the same state and content.
   - **Compose with the published image:** Restore the pinned 0.7 image. If needed, pull it with
     `docker compose pull plainbase`. Start it with `docker compose up --detach --no-build plainbase`.
   - **Compose from a checkout:** Use the saved 0.7 checkout. Build with
     `docker compose build --build-arg RELEASE_VERSION=0.7.0 plainbase`, using your rollback version
     in place of `0.7.0`. Start it with `docker compose up --detach --no-build plainbase`.

   Then [select the 0.7 client settings, verify and reopen traffic](#verify-each-switch).
4. To return to 0.8, close traffic, pause automatic restarts and offline writers, and stop 0.7.x.
   Reconcile the Rust configuration whenever Kotlin's effective settings may have changed. Check
   the service environment, HOCON includes and environment substitutions even if both `.conf`
   files are byte-identical.

   1. In the active `DATA_DIR`, back up both `plainbase.toml` and `roots.toml` if present, then
      move them out of their active filenames. Keep the backups private.
   2. Resolve any `roots.conf.bak` before converting. If a legacy file was removed on purpose,
      check which settings and roots its absence selects. Run the [converter](#what-the-converter-refuses)
      on the remaining `.conf` files. If it refuses a HOCON shape such as an include or
      environment substitution, flatten the effective Kotlin settings in a private copy and
      convert that copy, or write the equivalent TOML directly. Put the reviewed TOML in the
      active `DATA_DIR`, check that the service user can read it, and retain the original `.conf`
      files. With no legacy inputs left, reconcile directly in TOML.
   3. Compare the result with the TOML backups and carry forward any still-needed TOML-only
      settings. Review the auth mode, storage settings and environment overrides against the
      intended configuration.
5. Reapply the 0.8 launcher, service environment and OS trust settings, including any changes
   from reconciliation. For Docker, check for root-owned files created during the rollback
   under [Docker run identity](#docker-run-identity). [Prepare and start 0.8](#prepare-and-start-08), then
   [select the 0.8 client settings, verify and reopen traffic](#verify-each-switch).

### Verify each switch

1. Check `/healthz` for the expected `version` and `roots`. Verify the state path or Compose mount
   and content locations.
2. Select the target version's client settings before testing authentication, reads and search.
   For 0.8, switch MCP clients to
   [Streamable HTTP](connect-your-agent.md#2-point-your-mcp-client-at-the-streamable-http-endpoint)
   and make builtin login, setup and password-reset scripts send
   [JSON with `Content-Type: application/json`](http-agent-workflow.md#builtin-login-setup-and-reset-requests).
   For 0.7, switch MCP clients back to legacy SSE and restore the saved 0.7 builtin auth scripts
   if needed.
3. Test the expected authentication behavior, including the login script if you use one. Then read
   and search for a known page with the clients and credentials you plan to use. If discussions are
   enabled, open a known thread too.
4. Once the checks pass, reopen traffic and resume automatic restarts and offline writers. If you
   used a temporary Compose override, restore the saved restart policy on the verified container
   (for example, `docker update --restart=unless-stopped CONTAINER_ID`) and stop using the override.

## The content tree is plain Markdown on disk

Plainbase's canonical content tree is **plain Markdown on disk** - the tree *is* the product. Because
of that, standard tools work directly on your content with **no Plainbase process running**:

```
rg "rolling deploy" content/        # ripgrep across the tree
grep -r "owner: platform" content/  # frontmatter scan
fzf < <(find content -name '*.md')  # fuzzy file navigation
```

This is a **documented product property, not a feature to build**. Plainbase's search is *additive* -
ranked, section-granular, and cited - never a gatekeeper between you and your files. If Plainbase
is down, your content is still fully readable, searchable, and editable with the tools you already
have.

### Embedded Mermaid diagrams

Markdown pages may include a lowercase `mermaid` fence. Plainbase renders supported diagrams in the
browser while keeping the Markdown source authoritative and readable when a diagram is malformed or
unsupported:

~~~markdown
```mermaid
flowchart LR
  author[Markdown file] --> page[Plainbase page]
```
~~~

Each diagram is limited to 50,000 source characters. Mermaid also enforces a 500-edge limit for
flowcharts and agent-flow diagrams; other diagram types do not share that edge limit. Rejected
diagrams remain visible as source. Rendering runs in the browser, so complex diagrams can briefly
delay interaction even within these limits.

### Standalone Mermaid files

Lowercase `.mmd` files are indexed as read-only diagram leaves. The tree and folder listings link to
`/browse/{root}/{path}`; that route serves the SPA shell, which fetches the guarded raw source from
`/assets/{root}/{path}` and renders it with the same Mermaid limits as embedded fences. The source
download remains the file on disk, including its original bytes. Missing, unavailable, or unauthorized
source reads are shown as the normal error state; a valid browser address can still load the shell.

Standalone Mermaid document creation and proposals are intentionally unsupported. Edit or add the `.mmd`
file with filesystem tools, then let the normal watcher or a manual rescan update navigation.

### Callouts and task lists

Use one of the five fixed callout markers as the first line of a quoted block. The remaining lines are
ordinary Markdown, so links, lists, headings, code, and nested callouts keep their normal behavior:

~~~markdown
> [!NOTE]
> This is a visible note.
>
> - It can contain a list.

- [ ] Open task
  - [x] Nested completed task
~~~

Keep a quoted blank line (`>`) after the marker when a body line is `===` or `---`, so it remains body text instead of becoming a heading.

`NOTE`, `TIP`, `IMPORTANT`, `WARNING`, and `CAUTION` are recognized in uppercase only. Task checkboxes
are disabled display controls; edit `[ ]`, `[x]`, or `[X]` in the Markdown file to change a task. The
same rendering is used in the editor preview. A `[!NOTE]` marker that is also a defined link-reference label,
or a marker with same-line body text, stays an ordinary quote.

To add a callout, open the page editor and use the `Callout type` chooser beside `Insert callout`. The
chooser starts at `NOTE`; choosing a type does not insert anything until the action is clicked. With a
selection, the command wraps every touched source line (not only the selected characters); with no selection,
it inserts after the current nonblank line or at the current blank line. The generated `Callout text`
placeholder is selected for replacement. The block remains ordinary Markdown: preview it, then choose
`Save` explicitly to write it. Conflicts and other save failures keep the editor buffer for recovery.

## Search freshness: editing files outside Plainbase

Plainbase watches **every root that is available at startup** (`CONTENT_DIR`, or each `roots.*.path`
when a `[roots]` table is configured) and re-indexes when files change, so an edit made outside
Plainbase (in your editor, via `git checkout`, etc.) becomes searchable automatically. The end-to-end
latency is **debounce (0.5 s) + a full index rebuild + the search sync**.

A root whose path is missing at startup gets no watcher (there is nothing to watch) and serves 503
until you restore it and restart - see
[Multiple roots: what happens when one is not there](#multiple-roots-what-happens-when-one-is-not-there).

### Platform note - the 5-second promise binds Linux

On a Windows host, use the Linux binary under WSL2. Run `uname -m` inside the distribution
and choose `plainbase-linux-x64` for `x86_64` or `plainbase-linux-arm64` for `aarch64`.
Keep both `CONTENT_DIR` and `DATA_DIR` inside the distribution's Linux filesystem (for example,
`/home/<user>/plainbase/content` and
`/home/<user>/plainbase/data`). Do not place either directory under `/mnt/c`, `/mnt/d`, or another
Windows-mounted drive: the paths look Linux-like, but the underlying Windows filesystem retains
different permission, symlink, file-identity, watcher, and performance semantics. For `DATA_DIR` the
stakes are data integrity, not just semantics: Plainbase relies on cross-process advisory file locks
(`DataDirLock`), SQLite's locking, and atomic rename plus directory fsync, none of which is reliable
over the `/mnt/*` 9P translation layer. The Linux watcher and latency target apply on the distro
filesystem.

For Docker Desktop, run Compose from a checkout inside the WSL distribution and bind-mount
content from that Linux filesystem. A Docker-managed named volume is appropriate for `DATA_DIR`.
See the [Docker Compose quickstart](../README.md#quickstart-docker-compose) for release images and
local staging.

- **Linux** uses inotify. The five-second target applies to small and mid-sized trees.
- **macOS** uses FSEvents. The Linux latency target applies to Linux deployments. If an external edit
  has not surfaced, run
  `POST /api/v1/admin/rescan` to scan all available roots and update the published snapshot.
  Running-server reindex uses the existing published snapshot. Use rescan for a fresh disk edit.
  In public mode, which does not serve the admin endpoints, restart: the boot rescan picks the edit up.

### Tree-size scaling caveat

The 5-second figure is **scoped to small/mid trees.** End-to-end latency is debounce + a *full*
index rebuild + the sync; at the 1,000-page corpus the rebuild budget alone is under 5 s, so the
end-to-end promise holds only where the rebuild is roughly ≲ 4 s. **Large trees converge at rebuild
speed, not in 5 seconds.** [Manual reindex/rescan](#manual-reindex-the-two-paths) is available
outside public mode, and an incremental indexer is
the named future path (not built today).

## Manual reindex: the two paths

Both rebuild the search index; neither changes a content file, and neither is the tool for
surfacing a *fresh* disk edit on a running server (that's `rescan` - above). The endpoint rebuilds
from the live published snapshot; the offline CLI re-scans the tree itself (no server is running to
hold a snapshot). In public read-only mode, `POST /api/v1/admin/reindex` and `/rescan` return 404:
restart the server to rerun the boot rescan, or stop it and run `plainbase reindex` to rebuild search from scratch.

### `POST /api/v1/admin/reindex` - prefer this on a RUNNING instance

Reindexes in-process against the live published snapshot, with a single-flight guard: a concurrent
call returns `409 reindex_in_flight`. This forces a full generation-swap rebuild of the search
engine - distinct from `POST /api/v1/admin/rescan`, which re-runs the page-index pass and then
*diff-syncs* the engine. Use reindex when you want the search index rebuilt from scratch (e.g. after
restoring or replacing `search.db`).

```
# auth.mode=off (the local-dev tier) - no auth/CSRF. Behind a proxy or with builtin auth, this
# admin mutation needs an authenticated session + the X-CSRF-Token from GET /api/v1/session.
curl -X POST http://localhost:8080/api/v1/admin/reindex
# {"status":"ok","pages":42}
```

`pages` counts published pages accepted as input to this rebuild. Pages currently retired and unbound are
excluded, even if an older published snapshot still contains them. The count can therefore be smaller than the
snapshot, and it does not include additional unretired rows carried forward from the search engine. Reindex does
not change the published page snapshot or its checkpoints.

### `plainbase reindex` - the OFFLINE/ops path

Run this only with the server **stopped**, using the same launch CWD, environment, DATA_DIR and
content/root configuration as that server instance (including from a script or scheduler):

```
plainbase reindex
# reindex: rebuilt the search index for 42 page(s) under /abs/path/to/content
```

The command inherits the instance's configuration. If the server uses the home default, use the
same HOME; if it sets DATA_DIR explicitly, supply that same value. Preserve its CONTENT_DIR or
configured roots and launch CWD so relative paths still select the same content. Do not introduce
a different DATA_DIR for reindexing.

The CLI's fresh complete page pass binds the scanned pages before its explicit swap. On a fresh `DATA_DIR`, this
matches the accepted input and resulting engine count. The running API rebuild instead filters the existing holder
after current retirement authority is read; its accepted count can therefore differ from the CLI's fresh scan when
the holder includes a newly retired page. Both paths may carry additional unretired engine-only rows outside the
reported input count.

The CLI requires every configured root to be available and the page pass to be complete; otherwise it refuses the
search generation swap.

Like `serve`, the offline CLIs (`reindex`, `adopt`) read `DATA_DIR/plainbase.toml` (env still wins), so a
file-configured `storage.backend=object` makes them operate on the bucket mirror - not the local
content root, like the running server for the same `DATA_DIR`. An operator setting for
`roots.docs.path` overrides `CONTENT_DIR`. The offline commands also use roots registered in `roots.toml`.

**Do not run `plainbase reindex` against a live server** - use the endpoint instead, or, in public mode,
stop the server first. The CLI and a
running server are separate processes with separate write monitors; while SQLite's own locking
prevents *corruption*, it does not prevent the CLI silently publishing an *older* generation over the
server's newer one (a freshness regression). To make this safe, both the server
and the CLI take an advisory lock on `DATA_DIR/plainbase.lock`: the server holds it for its lifetime,
and the CLI **refuses to run while a server holds it**, exiting with:

```
reindex: a Plainbase server is holding /abs/path/to/data - stop it, or use POST /api/v1/admin/reindex on the running server unless it is in public mode
```

Exit codes: `0` success, `1` runtime failure (including the lock refusal), `2` usage error.

**If an operation fails with `database is locked`:** app DB transactions use `BEGIN IMMEDIATE`, including read-only
transaction bodies, so they take SQLite's reserved write lock when they open. Ordinary bare `SELECT`s are not
wrapped in those transactions and can coexist with a reserved lock, while overlapping read/write lifetimes can still
delay a writer's commit. If a reindex or large publication is in flight, wait for it to finish and retry after
contention clears.

The app DB is not WAL; the derived `search.db` and `discussions.db` use WAL and have separate busy timeouts.

## `search.db` and `discussions.db` are derived state

`DATA_DIR/search.db` is rebuildable from the content tree at any time and **deletable with zero data
loss** - there are no migrations, ever. Delete it and reindex (or just restart, or let the next
content change trigger a rebuild): the engine-truth diff self-heals from an empty index back to the
full corpus. `DATA_DIR/discussions.db` is also derived; [Discussions](#discussions) below covers its
file authority and rebuild procedure. In local mode the configured content roots are authoritative;
in object mode the bucket is authoritative. `DATA_DIR/plainbase.db` carries the other durable state.

One clarification on the delete-and-rebuild path: **stop the server before deleting either derived
database**, including its SQLite `-wal` and `-shm` sidecars when resetting it. Deleting a database under
a running server unlinks it while the server's open connections keep reading and writing the unlinked
copy, so the on-disk file only reappears on restart. On a *running* server outside public mode, use
`POST /api/v1/admin/reindex` to rebuild search in place instead of deleting `search.db`. In public
mode, restart to pick up edits, or stop the server and run `plainbase reindex` to rebuild search from
scratch.

## Discussions

Discussions support enabled editable local roots (default-on). Set `roots.<name>.discussionsEnabled = false` in the
declaring `plainbase.toml`, restart the server, then reload browser tabs to disable access and UI.
Files and Git history are preserved. Re-enable, restart, and reload tabs to reparse the preserved files and obtain fresh availability. The root registry
is immutable for each run; there is no runtime hot reload or supported seamless toggle in an open tab.
Read-only and object-mode roots report them unavailable;
see the [support and authorship rules](configuration.md#discussions-support-and-authorship).

The page discussion workspace waits for tree metadata identifying the page's owning root. If that
metadata is unavailable and nothing is cached, ordinary page content remains usable and **Retry discussion
availability** retries the tree request. Known cached metadata still governs access, including an explicit
false flag. Direct root/thread discussion URLs can fall back to a server read when tree metadata cannot
be loaded, obtaining the server's unavailable envelope; an explicit false flag still hides their content
and prevents that read.

Each root owns this hidden collection (discussion and comment IDs are canonical lowercase UUIDv7):

```text
<root>/.plainbase/discussions/
  <discussion-id>/
    discussion.md
    <comment-id>.md
```

These are authoritative user files, excluded from ordinary page content. Back up the full root,
including `.plainbase` and Git history; `DATA_DIR` alone cannot recover comments. External editing
is possible, but known records parse strictly: malformed or partial files appear unreadable or
incomplete. Unknown frontmatter is preserved on rewrites. Keep real files and directories, not
symlinks. [Request and file limits](http-agent-workflow.md#discussion-limits) are fixed bounds.

The original anchor is immutable evidence. Current matches and list quote previews use the latest
intentional reattachment when present; detail keeps the original and latest anchors separately.
To reattach an open quote discussion in the UI, select fresh source, preview it and explicitly confirm
the new passage. Page-level discussions cannot be reattached. Retracted comments cannot be edited
or restored in this UI. Root history mode controls attributed `discussion: <action> <id>` commits;
it does not change file authority. Edit, retract and purge affect current files, and earlier bodies
may remain in Git and backups. Purge removes a comment, not the marker or its history.

### Watching and rebuilding

The discussion watcher covers enabled editable local roots available at boot, with at most two directory watches
per root: `.plainbase` and `.plainbase/discussions`, not one per discussion. Full reparses scheduled every
60 seconds handle edits inside existing discussion directories; this interval is not a freshness
deadline. Added roots require restart for watcher coverage; roots missing at boot require restoration
and restart. Overflow, invalidated watches or recovery can require full reparses.

### Discussion index unsynced state

An index failure logs an ERROR such as `discussion index for root 'docs' became unsynced: ...`.
Unsynced reads fall back to authoritative files and may do more work; unreadable files or unavailable
storage can still refuse reads. New discussion creation fails closed with `503 content_unreadable`
until the page-count index recovers. Recovery uses exponential backoff capped at five minutes;
a successful full reparse for the current recovery generation restores indexed reads.

`DATA_DIR/discussions.db` is derived SQLite state, rebuilt from root files at boot. Schema
mismatch rebuilds it rather than migrating it. For a manual reset, stop Plainbase, remove this
derived database and its `-wal`/`-shm` sidecars, then restart. Keep every root collection intact, including disabled roots.
Global derived-row truncation still runs at boot; disabled roots receive no per-root sweep, reconciliation, reparse or
precompute work. Ordinary content watchers are independent of the discussion flag.

### Uncertain writes and residual recovery

A failed response does not always mean no discussion files changed. Known Git commit failures
attempt rollback, which can itself fail; unknown commit outcomes leave files in place. Inspect the
current discussion, files and Git before deciding on another action after network loss, any `5xx`
on a discussion write or late `root_unavailable`. This includes `503 content_unreadable`, which can
leave residual files after a store failure. Do not automatically replay writes. Neither `discussion_commit_failed` nor
`discussion_commit_uncertain` supplies `Retry-After`. Other recovery headers are hints, not safe
write-replay instructions; see [discussion errors](http-agent-workflow.md#discussion-errors).

The UI retains failed drafts and unsaved text through nondestructive hiding. A successful create, reply,
or edit retires only its matching submitted buffer, including when it completes after disablement;
newer unsaved text remains. Restored edit text is identified as an unsaved draft; compare it with the current comment before
saving. Successful retraction or purge removes its obsolete edit draft. Draft buffers are local to the page/thread lifetime,
so copy unsaved text before the browser reload required for an availability change. A freshly reloaded tab starts with actions
closed and never submits automatically.
A confirmed write remains successful if the following view refresh
fails, and saved edits/retractions/purges suppress stale bodies. Use the discussion's **Refresh** and
inspect the fresh detail, loading further comment windows as needed. The in-app **Reload page** action only refreshes
reattachment source and invalidates preview/confirmation; it does not clear an uncertain write outcome.
Reloading a browser tab after a server restart is a separate operation.

Boot reparses files and, with history enabled, can best-effort reconcile readable entries within
their file caps to Git. This is not syntax validation: malformed records may enter history before
strict reparse reports them. With history enabled, recognized `.pbpurge.<comment-id>.md.<16 lowercase hex>`
tombstones can be restored when HEAD proves the target; unproven tombstones remain with warnings.
History-off leaves purge tombstones untouched. The separate age sweep
removes only recognized regular `.pbtmp.<16 hex>.tmp` files at least 24 hours old; it may clean empty
directories, but does not delete arbitrary hidden entries, incomplete markers or every purge residual.

Ordinary mutations refuse unreadable/incomplete records. Authorized comment purge is a narrow
exception: safe readable marker and target entries can permit removal even when marker syntax is
malformed, without decoding or repairing that marker. A missing marker remains
`404 discussion_not_found`. Purge does not erase history or backups.

For residual or malformed content, stop the server and back up the full affected root, including
`.plainbase` and Git. Inspect logs, marker/comment files and Git state; restore valid intended files
or deliberately remove confirmed unwanted residuals. Restart and inspect rebuilt views. Do not
synthesize a marker for unknown comments or delete `.plainbase` wholesale.

## Multiple roots: what happens when one is not there

The primary root is `docs`, but it follows the same unavailable-root path as every extra. If its directory
is missing or unreadable when `serve` starts, the server logs this warning and starts with that root marked
unavailable:

```
root 'docs' is not available at /srv/docs: it will serve 503 until the path is restored and the server restarted (its pages, aliases and checkpoints are left untouched)
```

Mounted root-dependent API, agent, asset, and write surfaces answer 503 until the path is restored and the
server is restarted (public mode mounts no agent or write routes, which answer 404). Browser navigation
is the deliberate exception: it serves the SPA shell with 200 so the client can render its own outage UI. A missing `docs` path is not the same failure as a config declaring the reserved root name
`main`: the latter refuses during config loading, before a path is checked. Offline commands have their
own fail-closed path checks; `serve` uses the unavailable-root behavior above. Public mode refuses to bind
when the resulting index has no pages.

Everything else in this section applies to **all** configured roots.

A configured root that is missing at boot, or whose directory vanishes while the server runs, is marked
**unavailable**. Two things matter operationally.

**1. Mounted root-dependent API, agent, asset, and write surfaces answer 503, never 404 - and that distinction is for your agents.** Public mode mounts no agent or write routes, which answer 404.

| answer | what it means to an agent |
|---|---|
| `404 page_not_found` | the page is unavailable in the requested visible scope. A root pin narrows that scope; this does not prove physical deletion. Keep citations/provenance until the source state is verified. |
| `503 root_unavailable` (+ `Retry-After: 300`) | the root's availability is unresolved. **KEEP citations and provenance**; retry reads after operator restoration/restart, honoring the delay. Inspect uncertain discussion writes before another action. |
| `503 absence_unverified` (`Retry-After: 30` when supplied) | the root is healthy but the page's absence is not yet proven. **KEEP citations and provenance**; retry reads as observations converge, honoring any header, without restarting the root. Discussion source admission can omit the header; inspect uncertain writes before another action. |

A root rejection before entry into an operation leaves no write. A late discussion failure can follow
persistence; [inspect its outcome](#uncertain-writes-and-residual-recovery) before submitting again.
Shutdown admission is a separate 503, `server_shutting_down`; see the [agent error table](connect-your-agent.md#4-roots-what-a-page-lives-under-and-what-its-errors-mean).
It carries no `Retry-After` promise. A root that is not serving also never reports
its pages as deleted, never reports a conflict against them, and never quietly succeeds a write into
them.

**2. Unavailability grants no new absence authority.** Its pages are carried forward in the index, and its
`id_map`, `url_alias`, `page_checkpoint` and `dirty_page` rows are left untouched. An outage cannot create a
new retirement, although a retirement already durably committed before the outage may still be cleaned from
derived search state. Its proposals stay decidable too: an APPLYING row stays APPLYING, a CONFLICTED row is
never terminally failed, and an approve or rebase against it answers 503 rather than rewriting the row.

### Checking, and recovering

`GET /healthz` reports every configured root:

```json
{
  "status": "ok",
  "version": "0.8.0",
  "roots": [
    { "root": "docs",    "available": true,  "limbo": 0 },
    { "root": "archive", "available": false, "reason": "vanished", "limbo": 0 }
  ]
}
```

The top-level `status` stays `"ok"`: this is a LIVENESS probe, and a vanished extra root must not flip
a k8s probe into a restart loop - a restart cannot remount a disk, and killing a server that is still
serving every other root only makes the outage worse. Alert on the `roots` array instead.

`reason` is omitted for available roots. For an unavailable root it is one of `missing_at_boot`,
`vanished`, or `watcher_failed`. Each root reports the number of page bindings in limbo as `limbo`.
`GET /api/v1/tree` carries the same bit as `"available": false` on the root's entry, with an empty subtree.

**Recovery is: restore the directory, then RESTART the server.** Unavailability is sticky on purpose -
a vanished root's scan and identity state cannot be trusted afterwards, so the server will not silently
re-adopt a directory that reappeared.

## URL surfaces and the top-level root grammar

The server route table treats the first segment as a root name on every root-scoped surface. Do not add a
`/docs` prefix before an extra root: `docs` is the primary root's name, while `extra` owns `/extra/...`.
The following table is the operator-facing status contract for the route families that are easiest to
misconfigure in a proxy or health check:

| surface | request shape | answer |
|---|---|---|
| Browser content (HTML/default) | `/{unknown-root}` or `/{unknown-root}/{path}` | 404 with the SPA shell body. An unknown first segment is not a path in `docs`; opted-in Markdown answers JSON 404 without a content lookup (see [HTTP API reference](http-api.md)). |
| Browser content (HTML/default) | `/{root}` or `/{root}/{path}` for a registered root | 200 with the SPA shell, except a readable live alias redirects 301 with `Cache-Control: no-store`. A live folder URL takes precedence over an alias at the same address, serving the shell for HTML and 404 for opted-in Markdown. Opted-in Markdown reads guarded source directly and returns 200 for readable aliases at uncontested addresses. Auth, lookup and outage failures return structured JSON, including 503 (see [HTTP API reference](http-api.md)). |
| Asset files | `/assets` | 400 `invalid_path`, because an asset path is required. `/assets/{unknown-root}/...` and `/assets/{registered-root}` answer 404; a registered root plus a path is required, such as `/assets/docs/infra/assets/diagram.svg`. |
| Embedded bundle | `/assets/index-<hash>.js` or the corresponding CSS path | 200 from the embedded bundle before the root split and before the content-asset read gate. The bundle check is root-blind. |
| Markdown file-path lookup | `/browse/{root}/{path}.md` | 400 `invalid_path` for a missing or bare root, 404 for an unknown root or missing page, and 302 to the current Markdown page URL for a readable registered-root path. The redirect is read-gated. |
| Standalone Mermaid shell | `/browse/{root}/{path}.mmd` | 200 with the SPA shell for a valid rooted diagram address, including a missing source; 404 shell for malformed or unknown diagram addresses. The source read remains guarded at `/assets/{root}/{path}`. |
| Agent page lookup | `/api/v1/pages/by-path` | 400 `invalid_path`, because a page path is required. A path whose first segment is not a registered root, or a bare registered root, is 404 `page_not_found`, never a lookup under `docs`; `/api/v1/pages/by-path/docs/guides/deploy-guide` is the rooted form. |
| Permalink | `/p/<id>` or `/p/<root>/<id>` | 302 when the page is found, 200 for a live path-collision loser, 300 for an ambiguous bare id, 404 for an unknown id, 400 for a malformed shape, 410 for a retired id, and 503 when a live page's root is unavailable. |

Once shutdown admission closes, the global `503 server_shutting_down` response can supersede the route-specific answers in this table.

The app route table owns these paths and their query strings. A reverse proxy must forward them unchanged,
must not rewrite `/assets/<bundle>` to the SPA shell, and must not add a second `/docs` prefix. The reference
Caddyfile forwards the application without a path rewrite.

### How fast is it detected?

**Within 5 seconds, whether or not anyone is using the root.** Each available root's watcher probes its own
directory on a 5-second interval (and treats the death of the root's own watch key as the same signal), so a
silent unmount, a dropped NFS/SMB share, or a `mv` of the directory is caught without anything having to
touch it. That matters because a rename or an unmount raises no file event of its own: the pages inside were
never modified, so there is nothing for an event-driven detector to see.

The other detectors remain, and they are faster when the root is in use: any write, any rebuild, and an
explicit `POST /api/v1/admin/rescan` all probe the root and mark it on the spot. There is no need to cron a
rescan for this.

Once marked, nothing serves that root's content - that is the invariant. The exposure is therefore bounded to
reads issued in the seconds *before* detection. Those reads do not themselves retire anything: the probes prevent a
missing root from becoming deletion evidence, while search reconciliation may still finish previously committed
retirements using durable authority.

### Reindexing while a root is unavailable

`POST /api/v1/admin/reindex` retains existing unretired search rows even when their root is unavailable, detached,
or absent from the published snapshot. It removes identities currently retired and unbound, including retirements
whose earlier search update failed. Retired pages still present in an older or carried snapshot are excluded from
search input, so that snapshot cannot reintroduce them. Reindex leaves the published snapshot and `page_checkpoint`
rows unchanged. Retaining engine rows does not make an unavailable root's content available.

Full search reconciliation reads the current retired-and-unbound identities accumulated over the app database's
lifetime. A generation rebuild also stages those identities as exclusions. This work can grow even when the live
tree is small; bounded insertion batches do not bound total work. Targeted page updates use an indexed lookup for
one rooted identity.

These operations share the serialized index builder. App DB contention can delay retirement reads; a retirement read
can hold a shared lock while consuming result rows, delaying a concurrent binding commit. If overlap exceeds the
configured three-second busy timeout, either read or commit may fail `SQLITE_BUSY`. This is conditional, not every
long read. A failed retirement read makes no search changes for that operation.

A targeted save whose bytes landed but whose search update failed follows the existing dirty-page recovery path. If
the identity remains retired and unbound, reconciliation can continue failing and logging across restarts; a retained
dirty row has no automatic expiry. A legitimate same-path reclaim permits indexing again. A dirty row already
removed by an accepted retirement proof is not recreated by the search failure.

### Adding or removing a root: a config edit plus a restart

`plainbase root add`/`remove`
(see [Configuration: the CLI and the two files](configuration.md#the-cli-and-the-two-files)) writes
`DATA_DIR/roots.toml`. Restart the server to load the new topology.
Restart also brings an added enabled editable local root into discussion watcher/index coverage.

`root remove <name>` does not touch the root's content or its database rows. Its pages keep their
`id_map`, `url_alias` and `page_checkpoint` rows exactly as they were; the rows just become
**detached**, because the name no longer names a configured root. `root add` of the **same** name
later revives them, and under per-root identity that revival is permalink-SAFE: each page keeps
its own `id:` and answers the same rooted `/p/{name}/{id}` it did before. Two things are still worth
naming:

- **Re-adding under a DIFFERENT name is not a free rename.** Permalinks and agent citations are rooted
  (`/p/{root}/{id}`), so the root's name is baked into every one of them. Bring the same directory back
  under a new name and the pages answer at `/p/{newname}/{id}` while the old `/p/{oldname}/{id}` URLs
  404 - the `id:` values are untouched; it is the ROOT segment that moved.
- **Rank only reorders source precedence.** `root add` APPENDS to `roots.toml`, so a re-added root
  ranks last - but rank decides SOURCE PRECEDENCE and the order a bare `/p/{id}` lists its candidate
  roots (see
  [Configuration: the order of the block](configuration.md#the-order-of-the-block-decides-source-precedence-not-permalinks)),
  NOT who "keeps" a shared id. Two roots holding the same frontmatter `id:` BOTH keep it, each at its
  own rooted permalink. `root remove` prints these consequences when you run it.

A same-name remove/re-add leaves every page with the same id and the same rooted permalink. **Renaming
a root, though, is a permalink-affecting operation** - prefer fixing the topology in one edit over a
remove now and an add-under-a-new-name later.

**If the removed root held every page binding in `DATA_DIR`, the next boot refuses to serve.** This is
the 100%-detached guard: a nonempty `id_map` whose roots are entirely disjoint from the
configured names looks like the wrong `DATA_DIR` or a wholesale-rewritten `roots.toml`, so `serve` fails
closed rather than silently minting fresh identities for a corpus it can no longer place. Add the root
back (or fix `roots.toml`), then restart.

The CLI stages a complete `roots.toml` in the state directory, then atomically replaces the live
file. A filesystem that cannot perform the replacement makes the command fail without copying over
the live file. Keep a backup of the managed topology. If the live TOML is damaged, restore known-good
TOML before restarting, or deliberately recover the desired topology from legacy `roots.conf` or
`roots.conf.bak` and convert it. A regular legacy backup is a recovery source for `roots.conf`, not a
backup of later TOML edits.

When removing the last managed root, resolve any `roots.conf.bak` entry first. If `roots.conf`
remains alongside the TOML, the CLI keeps an empty `[roots]` table in `roots.toml` so startup
continues to ignore the legacy topology. See [the root CLI](configuration.md#the-cli-and-the-two-files).

## When to upgrade to Meilisearch

Plainbase's default search is embedded SQLite FTS5 - zero containers, ranked and section-granular
out of the box (see [the content tree is plain Markdown on disk](#the-content-tree-is-plain-markdown-on-disk)
above: search is additive, never a gatekeeper). Meilisearch is a **deliberate future upgrade
tier**, not a gap in the default - reach for it when you want typo tolerance, meaningfully better
relevance ranking, or CJK tokenization that FTS5 doesn't do well.

Meilisearch runs **out of process**. Compute-hungry search features never live in the native
binary - the same pattern that keeps embeddings/OCR out of it too ([engineering rules](agents/engineering.md)). The
`docker-compose.yml` wiring for it is **reserved, not wired**: the `SEARCH_ENGINE`/`MEILI_URL`
lines there are commented out, and no `meilisearch` service exists in the compose file today.
Turning this tier on is future work - this section documents the intended shape, not something you
can flip on with an env var (there isn't one; see
[Configuration](configuration.md#meilisearch-is-not-a-config-key)).

Measure search latency and quality on a representative corpus before changing infrastructure.

## Backups

**Back up every store that holds authoritative content - and on a multi-root install that is more than one
directory.** Which stores those are depends on `storage.backend`:

- **local** (the default): run `plainbase root list` using the installed version and the service's state,
  environment and launch directory, then back up every listed local root. The primary `docs` root uses the operator's
  `roots.docs.path` when set, or `CONTENT_DIR` otherwise. Include extra roots from both `plainbase.toml`
  and `roots.toml`, even when the primary comes from `CONTENT_DIR`.
- **object**: the S3-compatible **bucket** is the authority - back *it* up, and `CONTENT_DIR` is ignored
  entirely (the Object-storage subsection below covers that case). Object mode is single-root today: a
  `[roots]` table cannot be combined with `storage.backend=object`.

In both modes, back up `DATA_DIR/plainbase.db` for durable identity, retirement, security and
workflow state. Back up `DATA_DIR/plainbase.toml` and `DATA_DIR/roots.toml` whenever present, plus
any `.conf` files and `roots.conf.bak` needed for rollback. Preserve service environment settings
and external configuration dependencies in private backups. Include `DATA_DIR/custom.css` and any
selected CSS or scheme files. See [theme deployment and editing](theming.md#deploying-and-editing).
`DATA_DIR/search.db` and `DATA_DIR/discussions.db` need no backup:
both are fully [derived state](#searchdb-and-discussionsdb-are-derived-state). Search rebuilds from the content tree;
discussions rebuild at boot from `.plainbase/discussions/` in each enabled editable local root. Back up all authoritative
collections with their content roots, including configured-disabled roots. Object-mode, read-only and non-local roots do not support
discussions. In object mode the mirrored content and `DATA_DIR/mirror-state` are likewise derived.
With Git enabled, preserve the local history as described below.

### Object-storage backend (`storage.backend=object`)

In object mode the S3-compatible **bucket** is the canonical content store - back IT up, the same way
you'd back up the content root locally. The mirrored content and `DATA_DIR/mirror-state` rebuild from
the bucket at boot. Before discarding the mirror, stop Plainbase and, if Git is enabled, preserve
`DATA_DIR/mirror/.git` or verify that the remote bundle contains its current tip. The final
shutdown upload can fail, leaving commits in the local repository alone. Back up `plainbase.db`
for durable identity, retirement, security and workflow state.

**Consistency requirement.** Object mode needs a bucket with **strong read-after-write AND strong LIST
consistency** - R2 and AWS S3 both provide this. On an eventually-consistent-LIST S3-compatible backend a
just-saved page can be transiently reaped from the mirror/index by a poll that LISTs a stale view (and, with
`git.enabled=true`, mint a spurious delete then restore commit) before the LIST catches up. Do not point
object mode at a backend that only offers eventual LIST consistency.

With `storage.backend=object` **and** `git.enabled=true`, commit-grained history over object mode is
available: every save commits over the `DATA_DIR/mirror` worktree exactly as local mode does, and the
`.git` history itself ships to the bucket as a bundle (`<prefix>/.plainbase/history.bundle`) on a
debounced cadence (20 commits or 300 seconds, whichever comes first, plus an immediate best-effort ship
triggered by a fresh process's first commit, plus a graceful-shutdown flush). That first-commit ship is
async, so a crash in the brief window before it completes can still lose that history: the bundle simply
hasn't reached the bucket yet. Losing `DATA_DIR` is then recoverable past
just content: the next boot fetches the bundle, restores `.git` from it, and reconciles any drift
between the bundle's tip and the bucket's current state into one commit
(`reconcile: bucket state at boot`). That reconcile's refreshed bundle is shipped SYNCHRONOUSLY on the boot
thread (bundle creation followed by a streaming PUT with a 10-minute request timeout) BEFORE the server starts serving,
so on a large-history restore
the boot can pause for that upload; the log line "shipping the refreshed DR bundle synchronously before
serving (a slow upload here is not a hang)" marks exactly that window - do not mistake it for a hang.

That reconcile carries one accepted, documented loss class: a proposal **apply** (an approval) that
lands inside the pre-crash cadence window - after the last shipped bundle, before the next one - has
its human proposer/approver **attribution** collapse into that single anonymous, server-identity
reconcile commit on the next boot. Content is never lost (the bucket stays authoritative throughout);
only the commit granularity and that window's human attribution are. The graceful-shutdown flush, the
20-commit/300-second cadence, and the first-commit-ships-immediately rule all bound how wide that
window can get.

The graceful-shutdown flush is attempted in the ordered shutdown path: Plainbase drains any in-flight cadence
ship and then attempts one final bundle before closing the object-store transport. Final shipping runs `bundle create`
and the streaming PUT sequentially, with a 600-second Git command deadline and a 600-second HTTP request timeout.
Their configured allowances total 20 minutes; the DR close forecast also includes two 30-second drain periods, for
21 minutes. This forecast is not a completion bound: admitted work and Git completion may outlive it, and lock waits,
file hashing and the other shutdown terms still need workload-specific allowance. If your orchestrator's termination
grace period (for example Kubernetes `terminationGracePeriodSeconds` or a Docker `stop` timeout) expires first, the
process can be killed mid-flush and that final window's commits fall into the same reconcile-on-next-boot class above
(content is still safe in the bucket). The process does not promise to return before that supervisor boundary; size
the supervisor from measured workload terms and retain forced termination as the final boundary.

**The bundle-growth plateau.** Every ship is a FULL `bundle create --all` (never incremental) followed by
a bundle PUT; every restore is a bundle GET followed by a whole-bundle `fetch`. Each of these FOUR
size-dependent bundle legs has its own deadline/request timeout: the two NETWORK transfers stream to/from a
file (never heap-buffered, so no OOM on a small replacement host) at `BUNDLE_TRANSFER_TIMEOUT_MILLIS`, and
the two GIT calls (`bundle create`, the restore `fetch`) run under their own `BUNDLE_GIT_TIMEOUT_SECONDS`
per-invocation override rather than the default ~30s hot-path git timeout. That is fine at the roughly-1k-page
contract this design targets, but the bundle only grows (history is never pruned), so past *some*
corpus/history size one of those four legs eventually starts exceeding its own 10-minute deadline/request timeout
and every ship or restore fails there. Deadline expiry does not promise prompt Git completion. A ship failure alone
is silent in the sense that content keeps serving fine - the only signal is the escalating WARN-then-ERROR log
(`SHIP_FAILURE_ESCALATION_THRESHOLD` consecutive failures) telling you the DR bundle has gone stale and stayed stale.
There is no separate metric or alert for this: watch that log line if your corpus/history is approaching a size where
a full `bundle create`/`fetch` or its network transfer could plausibly run past ten minutes.

A corrupt or partially-restored local `.git` (a process killed mid-restore, a manually-deleted `.git`
subpath) self-heals the same way ADR-0004 treats every other piece of `DATA_DIR`: git fails loud in a way
that is DEFINITIVELY "no real repo here" (absent, or an unborn/never-fetched HEAD), so
`DATA_DIR/mirror/.git` is renamed aside (`.git.pre-restore-<timestamp>-<uuid>`, dot-prefixed so it never
shows up as content) and the next boot re-restores cleanly from the bucket-shipped bundle - never a
silently-served partial repo. A `.git` that git merely **cannot read** in this environment (most commonly
a dubious-ownership refusal from a DATA_DIR ownership/UID change, or a permissions problem) is a different
case entirely and is deliberately NOT treated the same way: Plainbase cannot tell an unreadable-but-intact
repo apart from a genuinely broken one, so rather than guess and risk deleting a complete history it
aborts the boot with an actionable message naming the likely cause (ownership/permissions) and the fix.
Resolve the underlying ownership/permission issue and restart; nothing about the mirror is touched while
the boot is refusing to start. Those rename-aside husks are bounded: the newest 3 are kept and older
ones are reaped automatically on every bundle-restore boot (any boot that recovers an incomplete or
absent `.git`, so even legacy husks are bounded when the current boot mints none), so repeated
self-heals never accumulate unbounded debris.

<a id="unicode-spelling-refusals"></a>

**Unicode spelling refusals.** Hydrate refuses, on every platform, a bucket that spells one path two
ways for different files (Unicode NFC and NFD, such as a composed `é` and `e` plus a combining
accent); the error names both keys, and one must be renamed. On filesystems that keep NFC and NFD
names apart, hydrate keeps the spelling of a mirror twin (two spellings of one path in
`DATA_DIR/mirror`) that the bucket listing uses, when the mirror holds one of the right kind,
removes the other spellings, and fetches the listed pages again; a failed fetch leaves the kept copy
readable, as for any page. Without such a spelling, hydrate removes every spelling. Ignored and
dot-prefixed entries inside a spelling hydrate removes are deleted too and never fetched again,
because hydrate skips such keys when it lists the bucket. Hydrate refuses when a spelling it
removes, or on a restore the spelling it keeps, holds an unlisted file with an unconfirmed change,
when any spelling of a twin holds a symbolic link or an entry that cannot be read, when an entry
cannot be removed, when it cannot record that the twin's pages must be fetched again, and when the
orphan sweep finds a twin in a folder that could not be read before. Except for the restore check of
the kept spelling, these twin and spelling refusals stop ordinary and offline starts too, not only
restores. Rename the named key or fix the named entry, then start again; the `restore-pending` hatch
below does not bypass them.

<a id="stale-files-and-folders"></a>

**Stale files and folders.** On every filesystem, hydrate removes a mirror file where the bucket
lists a folder of that name (a file `img.png` where the bucket lists `img.png/x.md`), or a mirror
folder where the bucket lists a file, and fetches the listed pages. Hidden and ignored entries
inside such a folder are deleted too. Hydrate also forgets a remembered file where the bucket now
lists a folder, and a remembered page inside a folder the bucket now lists as a file, including
after `DATA_DIR/mirror` was deleted. It never treats a symbolic link as such an entry and never
follows one. Hydrate refuses when the entry is, or holds, an unlisted file with an unconfirmed
change, when it holds a symbolic link, when it cannot be read or removed, when hydrate cannot record
that the listed pages must be fetched again, and when the orphan sweep finds such an entry in a
folder hydrate could not read earlier in the boot. These refusals stop ordinary and offline starts
too, and the `restore-pending` hatch below does not bypass them; fix the named entry, then start
again. A bucket that lists both `docs` and `docs/x.md` still refuses restore boots; rename one key.
A running server's poll does not do this replacement, so a stale folder holding a hidden entry
blocks the listed file until the next start.

<a id="case-only-clashes"></a>

**Case-only clashes.** On a case-insensitive volume, such as a default macOS APFS volume, case-only
name clashes (such as `Guide.md` and `guide.md`) are unsupported, and hydrate can delete or refuse
such files. Every object-storage start logs a warning when `DATA_DIR/mirror` is on such a volume.
Keep `DATA_DIR` on a case-sensitive volume.

<a id="respelled-folders-on-linux"></a>

**Respelled folders on filesystems that keep NFC and NFD names apart.** When the bucket respells a
folder that the mirror already holds, a running server keeps the old mirror spelling, because a
second spelling beside it would be a twin.
Meanwhile, pages there keep their previous bytes, and pages the bucket adds under the new spelling
stay unavailable: the poll skips them every cycle, with one warning per blocking mirror entry. Once
a poll has listed the new spelling, saves and creates there fail with a retryable error before
reaching the bucket. A create in the window before that poll can still add a key under the old
spelling; the next start then refuses the bucket, which spells the folder two ways, until one key is
renamed. The poll still removes mirror files the bucket no longer holds under any spelling, but the
index confirms no page absence anywhere in that root, so search keeps pages deleted from the bucket.
The old spelling lasts as long as its folder. A file the bucket still lists under the new spelling
keeps the folder until the next start, which drops the old spelling and fetches the bucket's. Only
when the poll has removed every file in the old folder, because the bucket holds none of them, does
it prune the folder; the next poll then fetches the new spelling without a restart. When the bucket
respells a page's file name instead, the next poll fetches the new name and removes the old one.
Until that poll and its scan succeed, saves of the page fail with a retryable error before reaching
the bucket. A page with an unconfirmed change keeps its old name, and its saves fail, until the next
start, which replaces it with the bucket's copy. On volumes that fold the two spellings into one
name, such as macOS APFS or a Linux ZFS dataset with `normalization=formD`, none of this applies: a
respelled folder keeps its old on-disk name for good, and each save of a page under it costs one
extra bucket read. On HFS+, which reads every name back decomposed, a save of a page whose bucket
key has a composed non-ASCII character, such as a composed `é`, costs one extra bucket read too.

**Strict-hydrate boot-loop escape hatch.** On the restore path specifically (a bundle-restore/reconcile is
owed), hydrate runs *strict*: any bucket-fetch or mirror-write failure for a SINGLE key aborts the boot
outright. An incomplete mirror walk during the strict hydrate orphan sweep also aborts the boot. Git's
recovery commit follows the bucket listing, plus unlisted files an interrupted save still protects, and
the restore refuses when the mirror holds a symbolic link, when one of those files is missing, is not a
regular file, or is reached through a link, or when two of them name one mirror file (for example
`Guide.md` and `guide.md` on a [case-insensitive volume](#case-only-clashes)). A persistent failure,
such as an inaccessible bucket object, aborts every restart. With Plainbase stopped and a complete
local `.git`, remove `DATA_DIR/restore-pending` to take the ordinary warm startup path. This drops
the pending reconcile commit. The bucket remains authoritative for current content. The hatch does
not bypass the [spelling refusals](#unicode-spelling-refusals) that stop ordinary starts too, or the
[stale file and folder refusals](#stale-files-and-folders).

That `restore-pending` hatch only helps once `.git` is already complete. A CORRUPT bucket bundle is a
different failure: the GET succeeds, but the restore fetch itself fails (`fetch.fsckObjects` rejects the
bundle's contents), so `.git` never becomes complete and every restart re-fetches the same corrupt bundle
and re-aborts - the sentinel removal does nothing here. The remedy is to delete or replace the bucket's
`.plainbase/history.bundle` object directly (accepting the loss of the bundled commit-grained history).
Once that object is gone, the next boot's bundle GET comes back 404, which restore() reads as "no bundle" -
fresh-init a new local `.git` and proceed normally, same as any first-ever boot with git enabled. Content
itself was never at risk (the bucket's actual pages are untouched); only the pre-existing commit history
carried in that bundle is lost.

**Per-backend backup guidance.** Backups are operator-owned by decision (Plainbase ships the mechanisms
- the dirty-page journal, the git bundle, export - but never a backup schedule). Pick the recipe for
your store, sized to how much history you want:

- **Local (`storage.backend=local`):** [back up every configured root](#backups) and
  `DATA_DIR/plainbase.db` for durable identity, retirement, security and workflow state.
- **AWS S3 (or any versioning-capable store):** enable bucket
  [versioning](https://docs.aws.amazon.com/AmazonS3/latest/userguide/Versioning.html) plus a
  **noncurrent-version lifecycle rule** for near-free point-in-time restore. **Same-bucket caveat:**
  in-bucket versioning survives an accidental object overwrite, but it survives neither a bucket
  deletion nor an account compromise - real disaster recovery is an **off-bucket** copy (below).
- **Buckets without versioning:** use a **scheduled external copy**. For example, schedule `rclone sync`
  from R2 to a second bucket or host. Keep snapshots on the backup target when you need older versions.
- **Either provider, for real DR:** periodic `rclone` / `aws s3 sync` snapshots to a second
  bucket/host/cold storage - an off-bucket copy is the only thing that survives bucket deletion or
  account compromise.

**Git-on covers history everywhere.** With `git.enabled=true` you get commit-grained history regardless
of backend - a local `.git` worktree in local mode, the bucket-shipped `history.bundle` in object mode -
on top of whichever content backup you run.

**Point-in-time recovery.** Object mode + `git.enabled=false` + no external backup on a
bucket without versioning = **current-state durability only**. That is not
a bug; it is the sum of three explicit operator choices, the same posture a backup-less local deploy has
always had. The git-disabled startup WARN names it exactly: *"object mode with git disabled: no
commit-grained history; content point-in-time recovery is your backup schedule (see the backup
guidance)."* Change any one of the three choices to close the exposure.

What actually recovers if you lose `DATA_DIR` without a backup - and what doesn't - is the next
section.

## Losing `DATA_DIR`: what recovers and what doesn't

If `DATA_DIR` is lost, restore or reconstruct the effective configuration before starting the
server. Restore the TOML files and service environment from [backups](#backups), then verify auth,
root and storage settings. In local mode, point to every surviving content root. In object mode,
reselect the bucket and prefix so startup can rehydrate `DATA_DIR/mirror`. The application database
also holds durable state that requires a backup.

**Recovers on the next boot, automatically:**

- a fresh `plainbase.db`, created and migrated to the current schema,
- a rebuilt, fully populated `search.db`,
- a rebuilt `discussions.db` from `.plainbase/discussions/` in each enabled editable local root,
- the id of every page that carries `id:` in its frontmatter - those `/p/{root}/{id}` permalinks and
  citations keep working,
- `redirect_from` aliases (re-derived from frontmatter),
- with `storage.backend=object` **and** `git.enabled=true`: commit-grained **history**, up to the last
  shipped bundle - `DATA_DIR/mirror/.git` restores from the bucket-shipped `history.bundle`, and the
  boot reconcile captures exactly the divergence between that bundle's tip and the bucket's current
  state as one commit (see [Object-storage backend](#object-storage-backend-storagebackendobject)
  above for the accepted loss class on commits/attribution since the last ship).

**Lost, by stated trade-off:**

- users and password hashes - re-run `plainbase admin setup-token` to bootstrap the first admin
  (the server logs the same hint at boot when no enabled admin exists),
- agent API tokens - re-mint them; token secrets are shown once and never stored,
- sessions, roles, and the audit log,
- pending proposals,
- move-history URL aliases: old URLs from past renames 404 unless re-declared as `redirect_from`,
- ids of pages that never carried a frontmatter id - fresh ids are minted, so old `/p/{root}/{id}`
  permalinks and citations to *those* pages break.

**Mitigation, before disaster:**

- run `plainbase adopt --write-ids` so every page's identity lives in the tree itself and survives
  any `DATA_DIR` loss. It covers **every configured root**, and it **refuses to run** (exit 1, nothing
  written) if it cannot see one of them - a root it skipped would be a root whose ids stayed in
  `DATA_DIR` alone, which is the exact loss this command exists to prevent. If it refuses, restore the
  missing path and re-run: adopt is idempotent.
- Follow the [backup inventory](#backups) for every configured root and `DATA_DIR/plainbase.db`.
- back up `DATA_DIR/plainbase.toml` and `DATA_DIR/roots.toml` when present, along with any
  retained legacy configuration needed for rollback. Neither is
  reconstructable from the content trees: they're the only record of *which* directories are roots,
  under what names, with what `editable`/`history` settings, and **in what ORDER** - and the order is
  not cosmetic. The root NAMES are baked into every rooted `/p/{root}/{id}` permalink and citation, so
  a restore that brings a root back under a different name rots every citation into it; and a root's
  rank is its declaration order in the `[roots]` table, which decides SOURCE PRECEDENCE - the order a bare `/p/{id}`
  lists its candidate roots - not who keeps a shared id (two roots holding one `id:` both keep it, each
  at its own rooted permalink; see
  [Configuration: the order of the block](configuration.md#the-order-of-the-block-decides-source-precedence-not-permalinks)).
  Lose these files without a backup and a restore has the pages back but not the topology that made
  them a multi-root install.
- Advice: Back up selected CSS and YAML/YML scheme files directly in `DATA_DIR` or `DATA_DIR/themes`,
  plus `DATA_DIR/custom.css` and `DATA_DIR/plainbase.toml` whenever it holds a `[theme]` table, on a single-root install too.

When rehearsing recovery, test both the derived-index reset and loss of the entire state directory
with disposable copies. Compare search results and rooted permalinks before and after each drill.

### Object-mode DR drills (operator recipes)

One truth governs every object-mode restore: **content enters the mirror ONLY via a boot `hydrate()` or
the background poll** - never via `rescan`. `POST /api/v1/admin/rescan` re-scans the LOCAL mirror only
(it never LISTs or GETs the bucket), so it does NOT surface content you just restored INTO the bucket.
There is no on-demand forced-hydrate admin action today. Restore recipes reflect this:

- **Content restore (required drill).** Copy a backed-up tree into the bucket with any S3 tool
  (`rclone copy backup/ <remote>:<bucket>/<prefix>` or `aws s3 sync backup/ s3://<bucket>/<prefix>/
  --endpoint-url <endpoint>`), then EITHER **restart the server** (boot `hydrate()` pulls the restored
  keys) OR **wait up to `PLAINBASE_S3_POLL_SECONDS`** for the background poll to fetch the changed keys.
  On filesystems that keep NFC and NFD names apart, a restore that respells a folder the mirror
  already holds needs the restart (see **Respelled folders on filesystems that keep NFC and NFD
  names apart**). So does a restore that replaces a mirror folder holding a hidden entry with a file
  of that name (see [stale files and folders](#stale-files-and-folders)). Each mirror write reads
  its whole folder, so restoring many files into one very large folder reads that folder at least
  once per file.
  Do NOT expect `rescan` to surface the restored content. _Rehearsed for real: 2026-09-19 against
  Cloudflare R2 in an isolated two-page test prefix. The restored page 404'd before the copy,
  `rescan` answered 200 while the page stayed 404 (proving rescan never reads the bucket), and a
  restart served it with byte-identical content._
- **Bundle history restore (required drill, `git.enabled=true` only).** With disposable state and an
  isolated bucket or prefix, ship a valid bundle, stop the instance and make a known out-of-band edit
  to a page in the bucket. Restore the object and Git settings and service environment to a fresh
  `DATA_DIR`. Boot and verify `git -C <DATA_DIR>/mirror log` shows history up to the last shipped bundle plus exactly one
  `reconcile: bucket state at boot` commit containing the edit. If you skip the edit and the hydrated
  tree matches the bundle tip, expect zero new commits. _Rehearsed for real:
  2026-09-19 against Cloudflare R2 in an isolated test prefix. An API edit shipped a valid bundle;
  after an out-of-band bucket edit, a fresh `DATA_DIR` recovered the prior history plus exactly one
  reconcile commit. The bucket content survived byte-for-byte, and the re-shipped bundle contained
  the recovered HEAD before shutdown._
- **Per-object restore on a versioned S3 bucket.** On a versioning-enabled
  S3 bucket, `aws s3api list-object-versions` then copy a prior `versionId` over the current key; then
  restart or wait for the poll. For buckets without versioning, use an external copy as described in
  [Backups](#backups).

## Stopping Plainbase: SIGTERM and supervisor grace

`docker stop`, systemd and Kubernetes normally deliver **SIGTERM**. Plainbase also routes SIGINT through the
same shutdown path. The path is ordered: close HTTP admission and stop the listener, drain the final admitted
calls, close content watchers, drain rebuild/maintenance work, make the final object-mode DR attempt when
enabled, close transports and databases, then release the `DATA_DIR` lock. Dependent closes must not release
that lock while an admitted write is still completing.

Before the runtime hook has been installed, startup may still be doing boot preparation, hydrate/restore/reconcile
work, synchronous DR-bundle shipping, or the initial rebuild; see [Object-storage backend](#object-storage-backend-storagebackendobject)
for the slow-upload log cue. A signal in that window has no Plainbase shutdown acknowledgement; the supervisor
must rely on its process policy and may need to retry or restart. After the hook is active, the shutdown-rejection
response (`503`) is additive: it prevents new work from entering the closing system while existing admitted work
follows the ordered drain. The `shutting down: ...` and `shutdown complete in ...` stderr lines are the start and
completion cues; completion is the positive acknowledgement, and missing logs alone do not prove SIGKILL.

The HTTP connection drain has a **3-second grace interval** before remaining connection tasks
are stopped. The shutdown diagnostics budget 10 seconds for HTTP cleanup. Admitted work still
drains to completion. Watcher and scheduler joins, Git maintenance, DR bundle creation/upload,
transport close, ordinary I/O and lock acquisition can each extend shutdown.
Completion waits can also remain pending indefinitely when a collaborator or a shared writer never completes. The
8-second `WARN` is a shutdown diagnostic; it is not a supervisor deadline and does not force Plainbase to return.

A `shutdown wait: phase '…' exceeded its …ms forecast` warning identifies an incomplete phase. Current diagnostic inputs
are 10s per watcher, 180s for the three schedulers, 60s per unfinished Git-maintenance job, and 5s for each
transport/database/context/lock phase; HTTP uses 10s and DR uses 21min as described above. Pending construction adds a
5s estimate. The initial aggregate is frozen at the first owner drain; each phase uses its own entry snapshot, so later
maintenance work can change that phase's forecast without changing the initial aggregate. These are warning inputs,
not worst-case durations or supervisor settings.

The completion duration runs from the first owner drain through completed resource cleanup; it excludes signal
delivery and subsequent process exit.

### Derive the supervisor grace from the workload

Use the measured, representative completed operation for each admitted term and keep diagnostic forecasts
separate from capacity assumptions. The planning form is:

`G = H + W + R + M + C + S + Q + B + U + D + margin`

Here `H` is the final HTTP-call drain, `W` watcher close, `R` rebuild drain, `M` Git maintenance, `C` cadence
drain, `S` ship drain, `Q` the final Git-state probe, `B` bundle creation, `U` pre-request hashing plus the final
streaming PUT and `D` dependency/context/lock close. Account for a shared-lock wait once inside the operation
that incurs it; do not add overlapping lifetimes or add a measured whole-owner drain a second time. Record zero
explicitly only for an absent term under the stated workload. Count roots, pages, bytes, admitted jobs and the
actual runtime/storage endpoint in the measurement record. A deliberately held writer is a correctness test, not
a production-latency estimate. Any term whose completion is inherently unbounded cannot support a graceful
guarantee; the supervisor timeout remains a forced-termination boundary.

One local measurement before 0.8 used one root, 32 deterministic valid-ID Markdown pages of 4,096 bytes each (131,072
initial content bytes), one same-size authenticated PUT completed before SIGTERM, and Git disabled with no OBJECT
backend. Its initial rebuild was 139 ms, the PUT was 18 ms, and the owner's completed shutdown log was 1,026 ms;
that log is the measured `H + W + R + D` owner aggregate. The parent's 1,046 ms signal-to-exit interval is the
outer signal-through-post-exit-checks observation used for supervisor sizing. The 20 ms residual is derived from
those two observations, not a separately measured phase. Watcher, rebuild, and final-call activity were not
separately sampled, so they remain within the owner aggregate and watcher/scheduler close is not falsely zero.
For this Git-disabled LOCAL/OBJECT-absent workload
`M = C = S = Q = B = U = 0`; `Q` is the final Git-state probe and `U` is object prehash/upload. Lock waits belong
once inside the operation that incurs them. With one chosen 500 ms margin, `G_example = 1,046 + 500 = 1,546 ms`,
rounded once to a 2-second example supervisor setting. This is one historical local observation, not a product
default, capacity guarantee, or maximum; do not add the 500 ms margin again outside `G`. Remote OBJECT capacity
inputs remain provisional because endpoint, bundle-size, contention, cadence, ship, final-Git, and upload capacity
were not measured here. See the [historical shutdown and Git measurements](reports/server-shutdown-and-git-measurements.md)
for the source, runtime, method, values, and local raw-evidence custody.

The supervisor setting should use the derived value with the stated margin and rounding. Docker's Linux default is **10 seconds**;
Kubernetes' default `terminationGracePeriodSeconds` is **30 seconds** and includes `preStop`; both are often
too short. Docker Compose's `stop_grace_period` and `stop_signal` apply to the standalone Compose file actually
started. The repository's root `docker-compose.yml` (local development) and
`deploy/proxy/docker-compose.proxy.yml` (deploy/proxy) are separate stacks, not merged overlays; configure and
measure the one you run. The shipped image uses tini to forward signals and reap child processes. A custom image or Kubernetes
deployment should use a PID 1 that forwards signals and reaps children; Kubernetes has no universal Docker-style
init flag, and this guidance is neither a grace-period guarantee nor a new correctness prerequisite.

For Kubernetes, set `terminationGracePeriodSeconds` from the measured workload and account for any `preStop`
time inside that same window. For systemd, set `TimeoutStopSec` from the same calculation: it covers the
stop operation and service wait, after which systemd forcibly terminates the service tree. `KillMode=mixed`
keeps the main process graceful while ensuring the remaining cgroup is not left behind; there is no checked-in
systemd unit, so these are deployment settings rather than Plainbase defaults.

If a supervisor expires its grace, SIGKILL can interrupt a page write or leave a backup bundle truncated. A
write that already returned successfully has its own durability result, but an in-flight write or final backup
does not. On the shared write path, a stalled Git maintenance or save writer can block subsequent saves; an
independent read path can continue and observe different state. Inspect the next boot/reconciliation and the
shutdown log rather than treating forced termination as a clean completion.

## Operator signals (object mode)

What the object-mode diagnostics mean and what you do about each:

- **`durable_but_unmirrored`.** The write IS durable at the bucket; only the local mirror apply failed.
  Plainbase attempts immediate repair. Read the page back through Plainbase and compare it with
  the bucket object. Fix the local storage failure, such as a full disk or wrong permissions.
  If the mirror is still stale, restart to run boot hydration and dirty-page reconciliation,
  then check readback again. Polling skips updates for paths that still carry a dirty mark while
  the mirror holds their file, and restores a dirty page that is missing from the mirror.
- **`outcome_unknown`.** An ambiguous network outcome (the PUT may or may not have landed). The mark is
  retained; a boot hydrate-then-reconcile heals it, and a retry is safe (the conditional write makes a
  double-apply a no-op).
- **Retry-honesty signature: a 409 Conflict whose `current_content` equals what you sent.** That means
  your write already landed on a prior attempt - take the returned `current_hash` and move on. (The
  provider-level precondition code, R2's 412 for both create-conflict and stale-CAS, is absorbed by the
  adapter; operators only ever see the app-level 409.)
- **IAM signature: a green boot, then a persistent write 503 (403-mapped) on EVERY save.** The boot LIST
  verified list access. Check the PUT grant for the affected keys (see
  [Least-privilege IAM](deploy/object-storage.md#least-privilege-iam-stated-honestly)).
- **Outage signature: writes 503 while reads keep serving 200.** The bucket is unavailable.
  Reads continue from the local mirror. A boot attempted DURING an outage fails fast by
  design (the boot LIST self-check).
- **A throttled GET (503/SlowDown, 429) takes longer instead of failing.** The in-memory mirror GETs
  (hydrate and poll) alone retry, up to 3
  times with short backoff, before the failure paths above see them - a throttled LIST does not (nor
  does the streaming bundle-restore GET), so a
  throttled boot still refuses on its LIST self-check (the bullet above). The worst case per GET is round-trip
  inclusive: up to 4 request timeouts plus about 2 seconds of backoff, so about 2 minutes at the default
  30 s request timeout. A boot against a throttling provider is slow, never unbounded.
- **Startup TLS or signature refusal:** for TLS, repair the endpoint certificate or install the CA in the system
  trust store. For a signature rejection, check the endpoint, bucket, signing region, credentials and host clock. See
  [container trust and memory](deploy/object-storage.md#container-trust-and-memory).

## Adopting an existing repo

`plainbase adopt` gives an existing Markdown tree Plainbase-native page identity - a stable `id:`
in each page's frontmatter that survives moves, renames, and (per the section above) a lost
`DATA_DIR`.

**Adoption plans across all configured roots before writing.** It reads them all first, works out
every page's identity in one pass over the whole corpus, and only then writes (one section of output per
root, named). If any configured root's path is not available it refuses outright - exit 1, nothing
written - rather than half-adopt a corpus, and a root that disappears *while it is running* aborts the
run for the same reason. The reason is the whole point of the command: the ids of a root it skipped would
live in `DATA_DIR` alone, so that root would lose every permalink and citation in exactly the disaster
`--write-ids` is meant to survive. Restore the path and re-run (adopt is idempotent), or drop the root
from the block if it is gone for good.

**If the tree moves under it, it aborts - it never improvises.** Adopt only ever *replaces* a page it has
already read: it cannot create a file, and it cannot create a directory. So a root that is unmounted or
deleted mid-run is never quietly re-created on disk holding just the pages that run had got to (a partial
skeleton of your tree, possibly at a path that now points somewhere else entirely), and a page that is
edited or deleted after the plan was made is never overwritten with content derived from the stale read.
Any of these stops the run and names the page. **The remedy is always the same, and it is always safe:
restore the root (or let the tree settle) and re-run.** What an abort can leave behind is a page whose
`id_map` row exists while its file does not carry the `id:` line yet - which is exactly the state adopt
exists to repair, so a re-run converges on it. Adoption deletes nothing and is idempotent.

Reading everything before writing anything is also what lets it settle a page id that two files in ONE
root both claim (a copy-paste within a tree, say): the same id cannot live twice in one root, so one page
keeps it and the other is given a fresh one, reported as a `duplicate_id`. The SAME id in two DIFFERENT
roots is not a contest at all under per-root identity - a file copied between trees keeps its id in
BOTH, each root answering its own rooted `/p/{root}/{id}` - so adopt reassigns nothing there and reports
nothing. `adopt --write-ids --dry-run` previews those decisions without touching a file.
Materialization plans again, and newly generated IDs can differ from the preview.

Start read-only, always:

```
plainbase adopt --write-ids --dry-run
```

This is **PREVIEW mode** - it opens a read-only database driver and writes nothing at all,
database included; it prints what *would* be materialized and what *would* be refused (and why),
so you can review before committing to anything.

In object mode the preview inventories the current local mirror. An empty or stale mirror can
show zero pages or omit pages that materialization will hydrate and update in the bucket. Let the
server hydrate or poll the mirror, verify the mirror against the configured bucket and prefix, and
rerun the preview. Keep the bucket stable between that check and materialization.

When the preview covers the intended tree, stop the server and materialize:

```
plainbase adopt --write-ids
```

This writes an `id:` line into every page's frontmatter (MATERIALIZE). The CLI logs each intended
write (`intent: write id <id> -> <path>`) *before* performing it, so an interrupted run is
reconcilable - re-running `adopt` is idempotent. Local writes attempt an atomic rename first.
Only a cross-device rename error triggers the copy-and-delete fallback, which loses crash atomicity.

Bare `plainbase adopt` (no flags) is **RECORD mode** - it writes `id_map` rows to `plainbase.db`
instead of touching your files (and does create/migrate that database). It's the lower-commitment
option, but the trade-off below still applies until a page is actually materialized.

The trade-off: an unmaterialized page is keyed by its **path**, not a durable id - move it outside
Plainbase before adopting, and it gets a fresh id on adoption (the same trade-off as
[Losing DATA_DIR](#losing-data_dir-what-recovers-and-what-doesnt) above, from the disaster-recovery
angle). `--write-ids` is the fix: once a page carries its own `id:`, its identity lives in the
tree, not in derived state.

Exact usage: `plainbase adopt [--write-ids [--dry-run]]` - no other flag combination is accepted.

<a id="performance--the-startup-gate"></a>

## Startup performance

Measure startup from process launch to the first `200 /healthz`. An empty content directory
isolates startup overhead. A representative corpus includes the initial scan and index build and
gives a better estimate for a live deployment. Use disposable state and content for these checks.

**Cloud startup budgets (object mode).** A separate drill covers object-mode boot: warm under 3 s, cold
under 10 s at the ~1k-page contract. The bounds are strict. A median exactly at either threshold
fails. Run `scripts/ops/cloud-startup-budget.sh` against a real, prefix-scoped
~1k-corpus bucket. Keep these two limits in mind.

- **The drill needs a real bucket and credentials.** Run it against an isolated prefix with a
  representative corpus.
- **The warm number includes rebuild and startup.** Every boot runs a full
  `IndexBuilder.rebuild()` over the hydrated mirror before `/healthz` serves 200, so the warm number is
  exec -> first 200 `/healthz` INCLUDING that rebuild. At ~1k pages the rebuild can dominate - which is
  why the drill is measured at the ~1k contract, not against a trivial corpus.

Historical medians before 0.8: **cold 9562 ms / warm 2106 ms** - Cloudflare
R2, macOS (Apple Silicon, native binary) over a residential link, 1000-page corpus, 2026-07-29. Both
under budget (cold < 10 s, warm < 3 s). Read the cold number with its environment in mind: the budget
models the deployed topology (server adjacent to the bucket, ~1-3 ms RTT), so a residential-link pass
is the conservative case. The same drill measured 16-way lockstep fetching at ~25 s cold, which is what
sized the hydrate pipeline (64 concurrent fetches; chunks close at a 64 MiB declared-byte budget or
256 keys, whichever comes first, and the fetch loop closes a chunk early once ACTUALLY received bytes
reach the same budget).

### Git command deadlines and completion

Ordinary Git commands that Plainbase makes use of, including foreground maintenance and GC, use the executor's **30 s
command deadline** by default. Only DR bundle creation and restore fetch explicitly use a **600 s** per-invocation
override because they are size-dependent operations.
Deadline expiry records failure and initiates termination; byte caps and bounded observation slices do not impose
a helper-completion deadline. The process and its helpers can remain pending indefinitely, retaining the writer
and its locks and blocking subsequent saves. A supervisor owns the external whole-tree termination boundary.
There is no single exact total to quote because one save issues roughly a dozen invocations in sequence (capturing
HEAD, seeding a temp index, hashing the blob, updating it, writing the tree, creating the commit, updating the
ref, and a couple more). A wedged repository can therefore keep a save pending until its collaborators finish or
the supervisor terminates the process. The historical Git invocation rows and their source/runtime limits are
summarized in the [shutdown and Git measurements report](reports/server-shutdown-and-git-measurements.md).

## Operational logs and one-shot command output

Operational logs go to stderr. The executable defaults to readable text, and the container defaults
to JSON Lines. View either through your normal log collector:

```sh
./plainbase serve 2>plainbase.log
docker compose logs -f plainbase
kubectl logs -f deployment/plainbase
```

Run the Compose command from the original project with your usual project, Compose file and
environment file arguments.

Set `PLAINBASE_LOG_FORMAT=plain` and `PLAINBASE_COMMAND_EVENTS=plain` to use readable output
in the image. `PLAINBASE_LOG_LEVEL` filters operational logs in either format.

Run `plainbase --help` for the command list or `plainbase <command> --help` for command usage.
One-shot commands write results and reports to stdout, and usage errors and expected refusals to
stderr. Exit codes are 0 for success, 1 for runtime failures, and 2 for usage errors or certain
state-based refusals. For example, `admin setup-token` returns 2 if an enabled administrator
already exists and `--force` was omitted. Token commands print plaintext only on stdout.
`adopt --write-ids` flushes its pre-write event before mutating.
In `plain` event mode it goes to stdout. In `json` event mode it goes to stderr as a typed event.
See [logging and command channels](configuration.md#logging-and-command-channels).

## Known limitations

- **Audit log.** The audit log records write authorization decisions, including denied writes.
  Ordinary content read denials are unaudited. Administrative reads such as listing tokens go
  through the audited management permission check.

**Maintainer watch-items** (correct today, worth re-checking if the surrounding code moves):

- The editor's `bufferRef`/`commitBuffer` invariant - *every* buffer write must go through
  `commitBuffer`, which updates the ref in the same tick it schedules the `setState`, so the ref
  never lags the rendered buffer. A future edit that writes buffer state directly would silently
  reintroduce a stale-read race.
- The frontend token-discipline gate's known false negative: the fixed `COLOR_PROPERTIES` list
  only catches a **named color** (`red`, `white`, …) in a **listed** property. A named color in an
  *unlisted* property - a `box-shadow`, a gradient stop - slips through undetected. Hex literals and
  color functions (`rgb()`, `hsl()`, `oklch()`, …) are caught position-independently regardless of
  property, so this gap is narrower than it sounds, but it's real.

## Offline migration to the home directory

The server and offline commands default to `$HOME/.plainbase`. To keep your old state where it is,
set its absolute path as `DATA_DIR` in the service or cron environment. When `DATA_DIR` is unset,
`HOME` must be nonblank and absolute. A blank `DATA_DIR` is an error. Docker uses explicit
`/data`. Use `plainbase paths --json` to inspect selection without opening the configuration or
starting the server.

To copy an old installation offline, perform these steps in order. These are operator actions,
not an automatic migration. Never copy an active SQLite database or merge two state directories.

1. Record the old absolute DATA_DIR, original launch CWD, service/cron environment, all resolved
   content root targets, configuration symlinks, external inputs and secret sources. Relative
   CONTENT_DIR, `contentDir` and `roots.*.path` still use launch CWD. Resolve their actual absolute
   targets **before** changing declarations. Keep each root pointed at its recorded original target,
   including when the legacy configuration used substitutions referring to DATA_DIR. Do not move documents or roots nested in old DATA_DIR;
   a copied nested tree does not become a new content authority.
2. Stop the server **and every CLI writer/scheduler**. Account for both `plainbase.lock` and the
   independent `roots.lock`. A leftover lock file proves neither a live process nor quiescence;
   inspect the processes/service ownership. Never delete lock files to force access.
3. Back up the complete quiescent state directory, including dotfiles, `plainbase.toml`, `roots.toml`,
   retained legacy config and backup files, SQLite sidecars, themes and other state. Independently back up every actual content
   authority, including hidden discussion data and Git history (and the bucket in object mode).
   Preserve permissions and secret confidentiality. Review symlinks and external config dependencies:
   copying a directory does not make external files self-contained. Do not log config contents.
4. Choose a destination that does not exist. Create private staging beside it, copy and verify,
   preserving the original for rollback. The example below requires a separate, already protected
   backup parent and a separately backed-up content authority. Substitute reviewed absolute paths;
   run only after confirming step 2. Keep other operators from creating the destination throughout.

   ```sh
   set -eu
   umask 077
   old=/absolute/original/data
   original_cwd=/absolute/original/launch-directory
   backup_parent=/absolute/private/backup-directory
   destination="$HOME/.plainbase"
   case "$old" in /*) ;; *) exit 1 ;; esac
   case "$original_cwd" in /*) ;; *) exit 1 ;; esac
   case "$backup_parent" in /*) ;; *) exit 1 ;; esac
   case "$destination" in /*) ;; *) exit 1 ;; esac
   test -d "$old"
   test -d "$backup_parent"
   if test -e "$destination" || test -L "$destination"; then
     echo 'Destination exists; refuse to merge' >&2
     exit 1
   fi
   backup=$(mktemp -d "$backup_parent/plainbase-backup.XXXXXX")
   cp -pR "$old/." "$backup/"
   diff -qr "$old" "$backup" >/dev/null
   staging=$(mktemp -d "${destination}.staging.XXXXXX")
   # The private wrapper stays mode 700 even if cp preserves a less private state-root mode.
   mkdir "$staging/state"
   cp -pR "$old/." "$staging/state/"
   diff -qr "$old" "$staging/state" >/dev/null
   # Review permissions, symlink targets, includes/substitutions and old DATA_DIR references.
   # This example requires sqlite3 when the copied state contains a database.
   if test -f "$staging/state/plainbase.db"; then
     command -v sqlite3 >/dev/null
     test "$(sqlite3 "$staging/state/plainbase.db" 'PRAGMA quick_check;')" = ok
   fi
   # Pause here if verification/review fails; retain staging for diagnosis.
   if test -e "$destination" || test -L "$destination"; then exit 1; fi
   (
     cd "$staging/state"
     mv -n "$staging/state" "$destination"
     # The held directory inode must be the destination itself, not a child nested under it.
     test . -ef "$destination"
   )
   test ! -d "$staging/state"
   rmdir "$staging"
   ```

   If the destination contains legacy-only configuration and you will validate it with 0.8,
   [convert and review the destination's config](#upgrade-from-07x) now, while the server is stopped.
   Keep the original state and legacy config intact. Continue in the same shell after the review.

   ```sh
   cd "$original_cwd"
   DATA_DIR="$destination" /absolute/path/to/plainbase root list
   # Compare inventory to the recorded old instance before starting anything.
   # With original content/environment settings still in effect, start exactly one instance:
   DATA_DIR="$destination" /absolute/path/to/plainbase serve
   ```

   The directory-identity postcondition detects a move nested under a destination directory that
   appeared after the final absence check. It does not prevent every concurrent move: the precondition
   excluding concurrent operators still applies. If the move or postcondition fails, stop before any
   Plainbase launch and leave the original, backup and copied state (including any nested destination
   copy) for inspection. Do not retry the move blindly or perform destructive recovery.

   A byte-identical copy alone does not prove relative content paths, configuration symlinks or
   references into the old DATA_DIR are portable. Review those before publishing. Adjust only after
   recording actual content targets, and verify the reviewed copy again. The `quick_check` output
   must be `ok`; otherwise stop. Do not print secrets while investigating.
5. First validate with **explicit new DATA_DIR**, original CWD and environment/content settings.
   Check config/root inventory, document identity/permalinks, auth and ordinary operation. Never
   run old/new copies concurrently against the same content or bucket. The old CWD's `data`
   evidence still refuses an implicit launch even when home is populated. Keep explicit new
   DATA_DIR, or archive/rename old state only after success, without breaking nested content or
   external configuration dependencies. Use absolute content/root paths and review them before changing CWD.
6. Roll back by stopping the new instance first, then restoring original DATA_DIR/CWD/environment.
   After writes in the new instance, the untouched old copy is stale: do not discard new state by
   reverting to it. Back up and move the **current complete state** back offline, or restore a
   consistent matched state/content backup. No lock deletion or destructive cleanup is required.

The bounded legacy guard checks only launch-CWD `data` for `plainbase.db` and its WAL/SHM sidecars,
`plainbase.toml`, `roots.toml`, `plainbase.conf`, `roots.conf`, `roots.conf.bak`, `custom.css`, or `themes`. Even malformed or dangling entries count.
Access failures and a dangling `data` symlink refuse. A theme-name false positive can be resolved
with explicit absolute DATA_DIR. Empty/unrelated or cache/mirror/runtime-only directories do not
count. Same-directory aliases are allowed only when identity can be proven. This is not protection
against hostile concurrent filesystem replacement. See [configuration](configuration.md#data-and-content-path-selection).
