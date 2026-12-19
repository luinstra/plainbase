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

## Why Plainbase

- **Agent-native, not agent-bolted-on.** In-binary MCP over Streamable HTTP with scoped, revocable
  tokens. Connect Claude Code (or any MCP client) to your team's docs in minutes.
- **Humans stay in charge of proposals.** Agents open change proposals with diffs and rationale for
  human review; `commit` tokens write directly over REST only inside operator-configured globs.
- **No lock-in, structurally.** Your docs are a plain tree you can always walk away with, on disk or
  in an S3-compatible bucket. Git is optional history, and the search index is rebuildable.
- **One binary, no fleet.** A single Rust executable serves the bundled UI and embeds SQLite + FTS5
  search. Use [Docker Compose](#docker-compose) to run the same server in a container.

## Get started

Each path starts a fresh single-user install at http://localhost:8080. Upgrades, Windows and the
details are in the [Getting started guide](docs/getting-started.md).

### macOS app

Download [`plainbase-desktop-macos-arm64.zip`](https://github.com/luinstra/plainbase/releases/latest/download/plainbase-desktop-macos-arm64.zip)
(Apple Silicon, macOS 14 or later), unzip it and move `Plainbase.app` to Applications. The app is
not notarized, so macOS blocks its first launch: allow it under System Settings > Privacy &
Security > Open Anyway, or clear the quarantine flag first. With no existing configuration, the
first launch asks for a documents folder.

```sh
xattr -dr com.apple.quarantine /Applications/Plainbase.app
```

### Single binary

Grab `plainbase-linux-x64`, `plainbase-linux-arm64` or `plainbase-macos-arm64` (macOS 14 or later)
from the [latest release](https://github.com/luinstra/plainbase/releases/latest). On Apple Silicon:

```sh
curl -fL -o plainbase https://github.com/luinstra/plainbase/releases/latest/download/plainbase-macos-arm64
chmod +x plainbase
mkdir -p content
./plainbase serve   # CONTENT_DIR=./content DATA_DIR=$HOME/.plainbase by default
```

### Docker Compose

Download `docker-compose.yml` from the
[latest release](https://github.com/luinstra/plainbase/releases/latest), create a `content`
directory beside it, then start it:

```sh
docker compose up -d
```

This publishes plaintext HTTP on host loopback with auth off. For a multi-user deployment, see
[Reverse-proxy SSO](docs/deploy/reverse-proxy-sso.md); for anonymous publishing, see
[Public read-only mode](docs/configuration.md#public-read-only-mode).

## Connect your agent

Stop the server, run `./plainbase admin mint-token my-agent propose`, and start it again. Point your
MCP client at `https://<host>/api/v1/mcp` over Streamable HTTP with that bearer token. See
[Connect your agent (MCP)](docs/connect-your-agent.md), or
[Use Plainbase from an HTTP agent](docs/http-agent-workflow.md) for REST without an MCP client.

## Documentation

- [Getting started](docs/getting-started.md) - install paths, Windows, agent tokens and your data.
- [Configuration](docs/configuration.md) - the full environment-variable reference.
- [Theming](docs/theming.md) - custom light and dark themes, partial overrides and Base16/Base24 conversion.
- [Operating Plainbase](docs/operating-plainbase.md) - search freshness, reindex, adoption, backups, limitations.
- [Object-storage backend](docs/deploy/object-storage.md) - serve an S3-compatible bucket (R2-first) as the authority.
- [Connect your agent (MCP)](docs/connect-your-agent.md) - mint a token, connect a client, a worked session.
- [HTTP agent workflow](docs/http-agent-workflow.md) - curl + jq search, read, propose and track without MCP.
- [HTTP API reference](docs/http-api.md) - read URLs, page creation, Markdown negotiation, caching, write hashes.
- [OKF-compatible documents](docs/okf-documents.md) - concept frontmatter, author repair, producer boundaries.
- [Design summary](docs/DESIGN_SUMMARY.md) - architecture & product framing.
- [Backend architecture map](docs/backend-architecture.md) - current authority, transport and release behavior.
- [Development](docs/DEVELOPMENT.md) - building, the CI gates, release preparation and architecture rules.

## Contributing & development

`mise run build` is the verification floor; setup and the other gates live in
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). Contribution mechanics, including
the required DCO sign-off: [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[Apache-2.0](LICENSE). The Plainbase name and logo are covered by the
[trademark policy](TRADEMARK.md).
