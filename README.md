<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/plainbase-logo-dark.svg" />
  <img src="assets/brand/plainbase-logo.svg" alt="Plainbase" width="450" />
</picture>

_Internal docs humans enjoy and agents can actually work with._

Plainbase is a self-hosted docs workspace built AI-native from the first
commit: the same single binary that serves the web UI is an
[MCP server](docs/connect-your-agent.md) your agents connect to directly.
Agents search, read, and **propose** changes; humans review and approve them
in a built-in queue. Your content never stops being a plain tree of Markdown
files.

The maintained [backend architecture map](docs/backend-architecture.md) records current authority, recovery,
transport and release-gate behavior.

## Why Plainbase

- **Agent-native, not agent-bolted-on.** In-binary MCP over Streamable HTTP with scoped,
  revocable tokens - eleven tools over the same guarded services as REST, with
  shared successful response shapes and intentional transport-specific errors. Connect
  Claude Code (or any MCP client) to your team's docs in minutes.
- **Humans stay in charge of proposals.** Agents open change proposals with
  diffs and rationale for human review; operator-authorized COMMIT tokens can
  direct-write pages only within configured REST globs, and otherwise degrade to a proposal.
  PROPOSE and COMMIT tokens can also start discussions and add comments directly;
  those discussion writes do not enter the proposal queue.
- **No lock-in, structurally.** Your docs are a plain tree you can always walk
  away with. Local deploy: the
  `CONTENT_DIR` directory IS the authority - or, with a `[roots]` table, *every*
  configured root's directory is (each is a plain tree in its own right, and each
  one is content you back up) - manage them with `plainbase root add/remove/list`
  (see [Configuration](docs/configuration.md#the-cli-and-the-two-files)). Cloud
  deploy: an S3-compatible bucket IS the authority (a plain tree of objects any
  S3 tool can read); the local object mirror is a derived cache. Git is optional
  history, and the search index is rebuildable. Leaving with your content means
  copying those directories or syncing the bucket; preserve `plainbase.db` to
  retain database-only identity bindings, retirement history, security and proposals.
- **One binary, no fleet.** A single Rust executable serves the bundled UI and embeds SQLite +
  FTS5 search. Use the [Docker Compose quickstart](#quickstart-docker-compose) to run the same
  server in a container.

## Quickstart (single binary)

For an existing 0.7.x installation, follow the
[upgrade procedure](docs/operating-plainbase.md#upgrading-to-08-and-rolling-back) before stopping the old server.
The steps below start a fresh installation.

Grab a binary from the [latest release](https://github.com/luinstra/plainbase/releases/latest)
(`linux-x64`, `linux-arm64`, or `macos-arm64`). The macOS binary requires macOS 14 or later.
On Apple Silicon, run the following commands.

```sh
curl -fL -o plainbase https://github.com/luinstra/plainbase/releases/latest/download/plainbase-macos-arm64
chmod +x plainbase
mkdir -p content
./plainbase serve   # CONTENT_DIR=./content DATA_DIR=$HOME/.plainbase by default
```

The server and offline CLIs share `$HOME/.plainbase` for state and config. Existing implicit `./data`
installations must select their old state with an absolute `DATA_DIR` or follow the
[offline migration guide](docs/operating-plainbase.md#offline-migration-to-the-home-directory).
Content defaults to launch-CWD `./content`. Use absolute content and root paths when launching
from multiple directories. Run `./plainbase --help` for available commands or `./plainbase paths --json`
to see the selected state and config paths without starting the server.

Open http://localhost:8080. Point `CONTENT_DIR` at an existing Markdown tree
to adopt it as-is.

### Windows via WSL2

On a Windows host, run `uname -m` inside WSL2 and choose `plainbase-linux-x64` for `x86_64` or
`plainbase-linux-arm64` for `aarch64`. Keep both `CONTENT_DIR` and `DATA_DIR` in the distribution's
Linux filesystem (for example, under `/home/<user>/plainbase`). Windows-backed mounts such as
`/mnt/c` and `/mnt/d` retain cross-filesystem differences in permissions, symlinks, file identity,
watchers, and performance.

The same boundary applies to Docker Desktop: run Compose from a checkout in the WSL distribution and
bind-mount content from that Linux filesystem rather than from a Windows drive. See
[Operating Plainbase](docs/operating-plainbase.md#platform-note---the-5-second-promise-binds-linux)
for the supported layout.

## Quickstart (Docker Compose)

These steps start a fresh installation. To reuse a 0.7.x volume, follow the
[upgrade procedure](docs/operating-plainbase.md#upgrading-to-08-and-rolling-back) first.

Download `docker-compose.yml` from the [release assets](https://github.com/luinstra/plainbase/releases/latest).
It pins the Linux amd64/arm64 image by digest. Create a `content` directory beside it or point the bind
mount at your existing Markdown tree.

```sh
docker compose up -d
```

Open http://localhost:8080. This single-user setup publishes plaintext HTTP on host loopback with auth
off. For a multi-user deployment, see [Reverse-proxy SSO](docs/deploy/reverse-proxy-sso.md).
For anonymous publishing, see [Public read-only mode](docs/configuration.md#public-read-only-mode).

The repository's Compose file serves the demo docs from `fixtures/demo-docs` and builds its image
from a staged binary. On amd64, run the staging command from the checkout. Build the image only
after staging succeeds.

```sh
bash scripts/ci/stage-docker-binary.sh amd64
DOCKER_DEFAULT_PLATFORM=linux/amd64 docker compose up --build
```

Use `arm64` and `linux/arm64` together on arm64. The staging script builds the embedded frontend with
mise, then builds the Linux executable in Docker. Restage after source changes. The
image runs as root on Debian trixie-slim with tini, Git and OS CA certificates. It uses `/data` for
state, `/content` for documents and port `8080`.

## Connect your agent

Stop the server and mint the token against its configured `DATA_DIR`.

```console
$ ./plainbase admin mint-token my-agent propose
pb_a1b2c3d4e5f6a7b8_3hVZ…
```

Restart the same server after minting the token. For Compose, run the equivalent commands from
its original project:

```sh
docker compose stop plainbase
docker compose run --rm --no-deps plainbase admin mint-token my-agent propose
docker compose up -d plainbase
```

Configure your MCP client to use Streamable HTTP at `https://<host>/api/v1/mcp` with that bearer token.
For the Compose quickstart, use a TLS-terminating proxy for token-authenticated agent traffic.
The client gets `search`, `read_page`, `get_page_metadata`, `validate_links`,
`propose_change`, `list_changes`, `get_change`, `list_discussions`,
`get_discussion`, `start_discussion`, and `add_comment`. Page reads include raw
Markdown, proposals come back as unified diffs in the human review queue,
and token revocation takes effect on the next call. The full worked session, token
modes (`read-only` / `propose` / `commit`), and reverse-proxy notes:
[Connect your agent (MCP)](docs/connect-your-agent.md).
For a direct REST workflow that does not require an MCP client, see [Use
Plainbase from an HTTP agent](docs/http-agent-workflow.md).

## Configuration

| Env var | Default | Meaning |
|---|---|---|
| `CONTENT_DIR` | `./content` | Canonical, user-owned Markdown tree (local mode). Plainbase only writes here on explicit save/approve; ignored in object mode, where the bucket is canonical. |
| `DATA_DIR` | `$HOME/.plainbase` | App-owned state: SQLite DB, config, caches, search index. |
| `PLAINBASE_HOST` | `127.0.0.1` | Bind address. |
| `PLAINBASE_PORT` | `8080` | HTTP port. |
| `PLAINBASE_LOG_LEVEL` | `INFO` | Root log level (`ERROR`/`WARN`/`INFO`/`DEBUG`/`TRACE`/`OFF`). |

Put file settings in `DATA_DIR/plainbase.toml`. The root CLI maintains `DATA_DIR/roots.toml`.
Environment variables take precedence over file settings, except that `PLAINBASE_PUBLIC=false` cannot
turn off `public = true`. See the [configuration reference](docs/configuration.md) for all keys, auth
modes and proxy settings.

Operational logs go to stderr. `PLAINBASE_LOG_FORMAT` selects readable text or JSON lines,
`PLAINBASE_LOG_LEVEL` filters logs, and `PLAINBASE_COMMAND_EVENTS` controls one-shot command events.
The image defaults to JSON for logs and events. Command results, including one-time tokens, go to
stdout. See [logging and command channels](docs/configuration.md#logging-and-command-channels).

## Your data (hard rule)

- `CONTENT_DIR` - canonical, portable, user-owned content (local mode).
  Database-only identities and application state also require `plainbase.db`.
- Object mode (`storage.backend=object`) - the S3-compatible **bucket** is canonical, `CONTENT_DIR`
  is ignored, and the mirrored content is derived. With Git enabled, stop Plainbase and preserve
  `DATA_DIR/mirror/.git` or verify that the remote bundle contains its current tip before discarding
  the mirror.
- `DATA_DIR` - app-owned identity, workflow and security state, plus any theme files you place there. Never canonical content.
- Search indexes - fully derived. Stop Plainbase before deleting `search.db` and its SQLite
  `-wal` and `-shm` sidecars. On a running instance outside public mode, rebuild with
  `POST /api/v1/admin/reindex`; in public mode, restart to pick up edits, or stop the server and run
  `plainbase reindex` to rebuild search from scratch.

## Docs

- [Configuration](docs/configuration.md) - the full environment-variable reference.
- [Theming](docs/theming.md) - custom light and dark themes, partial overrides and Base16/Base24 conversion.
- [Operating Plainbase](docs/operating-plainbase.md) - search freshness, manual reindex, adopting
  an existing repo, backups, performance + the startup gate, known limitations.
- [Object-storage backend](docs/deploy/object-storage.md) - serve an S3-compatible bucket (R2-first)
  as the authority: setup, IAM, migration, platform support.
- [Connect your agent (MCP)](docs/connect-your-agent.md) - mint a token, point an MCP client at the
  server, a worked search → read → propose session.
- [HTTP agent workflow](docs/http-agent-workflow.md) - direct curl + jq search, read, propose, track,
  and optional guarded PUT examples without an MCP client.
- [HTTP API reference](docs/http-api.md) - document read URLs, page creation, Markdown negotiation, caching, and write hashes.
- [OKF-compatible documents](docs/okf-documents.md) - concept frontmatter, deliberate author repair, and producer boundaries.
- [Design summary](docs/DESIGN_SUMMARY.md) - architecture & product framing.
- [Backend architecture map](docs/backend-architecture.md) - current authority, transport and release behavior.
- [Development](docs/DEVELOPMENT.md) - building, the CI gates, release preparation and
  architecture rules.

## Contributing & development

`mise run build` is the verification floor; setup and the other gates live in
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). Contribution mechanics, including
the required DCO sign-off: [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[Apache-2.0](LICENSE). The Plainbase name and logo are covered by the
[trademark policy](TRADEMARK.md).
