# Getting started

Each path below starts a fresh single-user Plainbase at http://localhost:8080. For an existing 0.7.x
installation, including a 0.7.x Compose volume, follow the
[upgrade procedure](operating-plainbase.md#upgrading-to-08-and-rolling-back) before stopping the old
server.

## macOS app

The desktop app is a thin window on Plainbase's own web page. On launch it uses the Plainbase server
already running on this computer, or starts its bundled `plainbase serve` when none is running. A
remote server URL can be set in its Settings instead. Each release's app bundles that release's
server.

1. Download
   [`plainbase-desktop-macos-arm64.zip`](https://github.com/luinstra/plainbase/releases/latest/download/plainbase-desktop-macos-arm64.zip).
   The app needs Apple Silicon and macOS 14 or later.
2. Unzip it and move `Plainbase.app` to Applications.
3. The app carries an ad hoc signature and is not notarized, so macOS blocks the first launch of a
   downloaded copy. Allow it under System Settings > Privacy & Security > Open Anyway, or clear the
   quarantine flag first:

   ```sh
   xattr -dr com.apple.quarantine /Applications/Plainbase.app
   ```

4. On the first launch with no existing configuration, the app asks for a documents folder and
   writes `DATA_DIR/plainbase.toml`. The CLI's `plainbase serve` reads the same file.

The [desktop README](../desktop/README.md) covers how the app decides what to start, its settings
and its limitations.

## Single binary

The [latest release](https://github.com/luinstra/plainbase/releases/latest) attaches three
executables: `plainbase-linux-x64`, `plainbase-linux-arm64` and `plainbase-macos-arm64`. The macOS
binary requires macOS 14 or later. On Apple Silicon, run the following commands.

```sh
curl -fL -o plainbase https://github.com/luinstra/plainbase/releases/latest/download/plainbase-macos-arm64
chmod +x plainbase
mkdir -p content
./plainbase serve   # CONTENT_DIR=./content DATA_DIR=$HOME/.plainbase by default
```

Open http://localhost:8080. Run `./plainbase --help` for the available commands.

### State, config and content paths

The server and offline CLIs share `$HOME/.plainbase` for state and config. Existing implicit
`./data` installations must select their old state with an absolute `DATA_DIR` or follow the
[offline migration guide](operating-plainbase.md#offline-migration-to-the-home-directory).
Content defaults to launch-CWD `./content`. Use absolute content and root paths when launching
from multiple directories. Run `./plainbase paths --json` to see the selected state and config
paths without starting the server. See
[data and content path selection](configuration.md#data-and-content-path-selection) for the full
rules.

### Adopt an existing Markdown tree

Point `CONTENT_DIR` at an existing Markdown tree to adopt it as-is. To give its pages stable ids
that survive moves, renames and a lost `DATA_DIR`, see
[adopting an existing repo](operating-plainbase.md#adopting-an-existing-repo).

## Windows via WSL2

On a Windows host, run `uname -m` inside WSL2 and choose `plainbase-linux-x64` for `x86_64` or
`plainbase-linux-arm64` for `aarch64`. Keep both `CONTENT_DIR` and `DATA_DIR` in the distribution's
Linux filesystem (for example, under `/home/<user>/plainbase`). Windows-backed mounts such as
`/mnt/c` and `/mnt/d` retain cross-filesystem differences in permissions, symlinks, file identity,
watchers, and performance.

The same boundary applies to Docker Desktop: run Compose from a checkout in the WSL distribution and
bind-mount content from that Linux filesystem rather than from a Windows drive. See the
[platform note](operating-plainbase.md#platform-note---the-5-second-promise-binds-linux) for the
supported layout.

## Docker Compose

Download `docker-compose.yml` from the
[release assets](https://github.com/luinstra/plainbase/releases/latest). It pins the Linux
amd64/arm64 image by digest. Create a `content` directory beside it or point the bind mount at your
existing Markdown tree, then start it:

```sh
docker compose up -d
```

Open http://localhost:8080. This single-user setup publishes plaintext HTTP on host loopback with
auth off. For a multi-user deployment, see [Reverse-proxy SSO](deploy/reverse-proxy-sso.md). For
anonymous publishing, see [Public read-only mode](configuration.md#public-read-only-mode).

The image is Debian trixie-slim with tini, Git and OS CA certificates. It uses `/data` for state,
`/content` for documents and port `8080`. Its entrypoint starts as root and runs the server as a
non-root user; [Docker run identity](operating-plainbase.md#docker-run-identity) explains how it
chooses that user.

### Building the image from a checkout

The repository's own `docker-compose.yml` serves the demo docs from `fixtures/demo-docs` and builds
its image from a staged binary. Run the staging script from the checkout and build the image only
after staging succeeds. [Development](DEVELOPMENT.md#what-ci-checks) has the commands for amd64 and
arm64.

## Connect your agent

Stop the server and mint the token against its configured `DATA_DIR`, then restart the same server.
Copy the plaintext token it prints: Plainbase stores only its hash.

```sh
./plainbase admin mint-token my-agent propose
```

For Compose, run the equivalent commands from its original project:

```sh
docker compose stop plainbase
docker compose run --rm --no-deps plainbase admin mint-token my-agent propose
docker compose up -d plainbase
```

Configure your MCP client to use Streamable HTTP at `https://<host>/api/v1/mcp` with that bearer
token. For the Compose setup, use a TLS-terminating proxy for token-authenticated agent traffic.
The client gets the eleven tools listed in
[a worked session](connect-your-agent.md#3-a-worked-session). Page reads include raw Markdown,
proposals come back as unified diffs in the human review queue, and token revocation takes effect
on the next call. See
[Connect your agent (MCP)](connect-your-agent.md) for the full worked session and reverse-proxy
notes. For a direct REST workflow that does not require an MCP client, see
[Use Plainbase from an HTTP agent](http-agent-workflow.md).

### Token modes

A token is `read-only`, `propose` or `commit`. Agents open page change proposals with diffs and
rationale for human review. Operator-authorized `commit` tokens can direct-write pages only within
configured REST globs, and otherwise degrade to a proposal. `propose` and `commit` tokens can also
start discussions and add comments directly; those discussion writes do not enter the proposal
queue. See [mint an agent token](connect-your-agent.md#1-mint-an-agent-token) and
[per-root agent direct-commit globs](configuration.md#per-root-agent-direct-commit-globs).

## Where your data lives

Your docs are a plain tree you can always walk away with. The hard rules:

- `CONTENT_DIR` - canonical, portable, user-owned content (local mode). Database-only identities
  and application state also require `plainbase.db`.
- With a `[roots]` table, every configured root's directory is canonical. Each is a plain tree in
  its own right and content you back up. Manage them with `plainbase root add/remove/list`; see
  [the CLI and the two files](configuration.md#the-cli-and-the-two-files).
- Object mode (`storage.backend=object`) - the S3-compatible **bucket** is canonical, a plain tree
  of objects any S3 tool can read. `CONTENT_DIR` is ignored, and the local mirror is a derived
  cache. With Git enabled, stop Plainbase and preserve `DATA_DIR/mirror/.git` or verify that the
  remote bundle contains its current tip before discarding the mirror.
- `DATA_DIR` - app-owned identity, workflow and security state, plus any theme files you place
  there. Never canonical content.
- Search indexes - fully derived and rebuildable. Stop Plainbase before deleting `search.db`; see
  [derived state](operating-plainbase.md#searchdb-and-discussionsdb-are-derived-state) for its
  sidecar files and the rebuild paths.

Git is optional history. To leave with your content, copy those directories or sync the bucket.
Preserve `plainbase.db` to retain database-only identity bindings, retirement history, security
and proposals. [Backups](operating-plainbase.md#backups) lists everything to back up.

## Configuration basics

| Env var | Default | Meaning |
|---|---|---|
| `CONTENT_DIR` | `./content` | Canonical, user-owned Markdown tree (local mode). Ignored in object mode, where the bucket is canonical. |
| `DATA_DIR` | `$HOME/.plainbase` | App-owned state: SQLite DB, config, caches, search index. |
| `PLAINBASE_HOST` | `127.0.0.1` | Bind address. |
| `PLAINBASE_PORT` | `8080` | HTTP port. |
| `PLAINBASE_LOG_LEVEL` | `INFO` | Root log level (`ERROR`/`WARN`/`INFO`/`DEBUG`/`TRACE`/`OFF`). |

Put file settings in `DATA_DIR/plainbase.toml`. The root CLI maintains `DATA_DIR/roots.toml`.
Environment variables take precedence over file settings, except that `PLAINBASE_PUBLIC=false`
cannot turn off `public = true`. See the [configuration reference](configuration.md) for all keys,
auth modes and proxy settings.

Operational logs go to stderr. Command results, including one-time tokens, go to stdout.
[Logging and command channels](configuration.md#logging-and-command-channels) covers the log
format, level and command-event settings and the image's JSON default.

## Next steps

- [Operating Plainbase](operating-plainbase.md) - search freshness, reindex, backups and recovery.
- [Configuration](configuration.md) - every setting, auth modes, multiple roots and themes.
- [Reverse-proxy SSO](deploy/reverse-proxy-sso.md) - a multi-user deployment behind a proxy.
- [Object-storage backend](deploy/object-storage.md) - an S3-compatible bucket as the authority.
- [Plainbase desktop](../desktop/README.md) - how the macOS app starts, its settings and limits.
- [README](../README.md) - what Plainbase is, and the rest of the documentation.
