# Development

For contribution mechanics, including DCO sign-off, commit style and dependency policy, see
[CONTRIBUTING.md](../CONTRIBUTING.md). The [backend architecture map](backend-architecture.md)
lists the server crates.

## Building

- Install [mise](https://mise.jdx.dev) 2026.12.3 or newer. From the repository root, run `mise trust`
  once, then `mise install`. It installs the Node and npm pinned in [`mise.toml`](../mise.toml) and
  [`mise.lock`](../mise.lock).
- In a nested worktree under `.worktrees/` or `.claude/worktrees/`, set `MISE_CEILING_PATHS` (or
  `ceiling_paths` in your global mise config) to that parent directory. Otherwise mise also loads the main
  checkout's config, and a worktree whose branch has no `mise.toml` runs the main checkout's tasks
  against the main checkout.
- Install rustup and put its `cargo` and `rustc` shims on `PATH`. From `server/`, rustup
  selects the pinned channel and the Clippy and rustfmt components in
  [`rust-toolchain.toml`](../server/rust-toolchain.toml). Homebrew Rust ignores this file.
  Check `rustc --version` and `cargo --version` from that directory if a Rust task reports a mismatch.
- Use a host C toolchain for bundled SQLite and other native dependencies, and Python 3.11.4 or newer
  as `python3` for the build scripts and the release smoke. Full builds use one of the pinned builder
  hosts (macOS arm64, Linux x64 or Linux arm64). See [the Tinted tooling](../contrib/tinted/README.md).

Run these commands from the repository root.

```sh
mise run build
mise run rust:release
mise run rust:dist-check
```

`build` runs the frontend checks (`mise run frontend`), then `mise run rust` for Rust workspace
formatting, Clippy and tests. The Cargo checks use a fixture frontend. `rust:release` builds and embeds
the production frontend and writes the host executable to `server/target/release/plainbase`.
`rust:dist-check` builds that executable, runs the bundle and shell checks, and smokes the binary.
Build and test tasks never skip; only the npm install is skipped while its inputs are unchanged. On
macOS, `rust:test` leaves out the watcher tests that wait on live file events: macOS never reports a
write made while many event streams are still starting, as they are when the whole suite starts at
once. `mise run rust:test-native-watch` runs them one at a time, and Linux CI runs the
`plainbase-fs` ones in `rust:test`. Tests that start the real `plainbase` binary still open native
watchers on every platform. Set
`CARGO_NET_OFFLINE=true` to keep Cargo offline; `rust:lint`'s desktop lock check then needs the
desktop crates already cached, for example by one `cargo fetch --locked` in `desktop/`. `mise tasks`
lists the tasks; see [`mise.toml`](../mise.toml) and the [verification guide](agents/verification.md)
for required gates.

The server and offline commands default to real `$HOME/.plainbase`. Set up disposable state and content
before launching a development build.

```sh
umask 077
dev_dir=$(mktemp -d)
mkdir "$dev_dir/content" "$dev_dir/state"
export DATA_DIR="$dev_dir/state"
export CONTENT_DIR="$dev_dir/content"

server/target/release/plainbase serve
```

Use the same explicit paths when trying offline commands against the development instance. Stop it
before running a command that needs the state lock.

## What CI checks

The [PR and main workflow](../.github/workflows/ci.yml) runs its checks as parallel jobs: `frontend`
runs `mise run frontend`, `rust-lint` runs `mise run rust:lint` for formatting, Clippy, desktop lock
resolution and pins,
`rust-test` runs `mise run rust:test`, `rust-production-dist` runs `mise run rust:dist-check`,
`rust-deny` runs cargo-deny on `server/` and `desktop/`, `converter-test` runs the config
converter tests, and `desktop` runs `mise run desktop:check` and `mise run desktop:build` on an Apple
Silicon macOS runner, then uploads the bundled app as `plainbase-desktop-macos-arm64`. The enforced-auth, server-home, multi-root, startup, Playwright and Docker smokes
run against the Rust release executable. The Dockerfile copies the Rust executable from
`dist/docker/plainbase`. For a local image, stage it with the checkout's script.

```sh
bash scripts/ci/stage-docker-binary.sh amd64
DOCKER_DEFAULT_PLATFORM=linux/amd64 docker compose up --build
```

Pair `arm64` with `linux/arm64` on that architecture. Restage after source changes. The script builds
the frontend with `mise run frontend:build` and the Linux binary in Docker. BuildKit/Compose v2
packages the staged executable. For browser tests, use the mise tasks described in the
[verification guide](agents/verification.md#frontend-run-checks-through-mise).

The [tag workflow](../.github/workflows/release.yml) builds the production frontend with mise and
uses pinned Cargo release builds on the target platforms. It runs the release executable smoke on
each binary, packages the same tested Linux executables into the image, and bundles the desktop app
around the tested macOS executable.

## Release preparation

Feature and fix PRs record user-visible changes in [unreleased notes](release-notes/unreleased.md).
For newly refused behavior or changed compatibility, explain the change and operator actions under
**Before upgrading**, following the [0.7.0 notes](release-notes/0.7.0.md#before-upgrading). Keep these
concrete. Avoid turning a historical implementation detail into a new compatibility promise.

A release-preparation PR moves the relevant bullets into `docs/release-notes/<x.y.z>.md` and leaves
only the `# Unreleased` heading for subsequent changes. When reconciling a long-lived branch after
a release, retain only its new unreleased bullets. The versioned notes must be present at the tagged
commit.

Set `[workspace.package].version` in [`server/Cargo.toml`](../server/Cargo.toml) to `X.Y.Z`,
and `version` in [`desktop/Cargo.toml`](../desktop/Cargo.toml) to the same value.
From `server/`, run `cargo update --workspace` to refresh the workspace package versions in
[`Cargo.lock`](../server/Cargo.lock). Then run it from `desktop/`, which refreshes the desktop
package and the server crates it depends on in [`desktop/Cargo.lock`](../desktop/Cargo.lock).
Include all four files in the release-preparation PR before running the gates, which use Cargo's
`--locked` flag.
The [release workflow](../.github/workflows/release.yml) accepts `vX.Y.Z` and `vX.Y.Z-rc.N` and
requires the tag's base version to equal the workspace version. Both tags use `X.Y.Z.md`. A candidate
stamps `X.Y.Z-rc.N` into the binary, uses the image `ghcr.io/luinstra/plainbase:X.Y.Z-rc.N`, and
leaves the GitHub release as a draft.

Keep `desktop/` in step with `server/` in the same PR outside releases too. `rust:lint` catches only
toolchain pin, version and lockfile drift; a change that breaks the desktop build or its tests shows
only in `desktop:check`, which CI runs in its macOS `desktop` job. A change to `server/rust-toolchain.toml` or the workspace `rust-version`
also updates `desktop/rust-toolchain.toml` and `rust-version` in `desktop/Cargo.toml`. A dependency
change that reaches `plainbase-config` or the path crates it depends on, including a workspace
dependency in `server/Cargo.toml`, needs `cargo update --workspace` from `desktop/` and the
refreshed `desktop/Cargo.lock`. `desktop/Cargo.toml` repeats the exact indexmap, rustix,
signal-hook, tempfile and toml_edit pins, so bumping one of those in `server/` needs the same edit
in `desktop/Cargo.toml`, then `cargo update --workspace` from `desktop/`.

The release attaches three executables (`plainbase-linux-x64`, `plainbase-linux-arm64` and
`plainbase-macos-arm64`), `plainbase-desktop-macos-arm64.zip` holding the desktop app, the
`plainbase-convert-config.py` converter, a `docker-compose.yml` pinned to the published Linux
amd64/arm64 image digest, and `SHA256SUMS` covering the other six files.
Linux builds target Bookworm glibc. The Apple Silicon build targets macOS 14. The workflow checks
the Mach-O minimum-version metadata and smokes the binary on its macOS runner. The desktop app
bundles that executable. Its signature is ad hoc and it is not notarized. For Windows, use the
Linux executable under WSL2 with content and state in the distribution's Linux filesystem.
See the [platform guidance](operating-plainbase.md#platform-note---the-5-second-promise-binds-linux).

Create or push release tags only with the owner's authorization, including an existing instruction
delegating that release to an agent. Treat `v*` tags, including release candidates, as immutable.
Use a new tag when retrying a release with changed source. Inspect current repository rulesets when
preparing delivery. Complete the required checks and notes before tagging, and verify the release
workflow and artifacts afterward. Inspect post-merge CI separately.

## Pre-release checklist

Run `mise run build`, `mise run rust:dist-check` and, on Apple Silicon macOS,
`mise run rust:test-native-watch` and `mise run desktop:check`. The tag workflow checks the release
version, packaged executables and image separately. The object-storage checks below require real
credentials and a real bucket.

1. **Credentialed `plainbase s3-smoke` with the release executable on each release platform**,
   using R2 as the primary provider and AWS S3 when credentials are available. Use a scratch bucket
   with list, read, write and delete access, and keep certificate validation on. Set
   `PLAINBASE_SMOKE_ENDPOINT`, `PLAINBASE_SMOKE_REGION`, `PLAINBASE_SMOKE_BUCKET`,
   `PLAINBASE_SMOKE_ACCESS_KEY_ID` and `PLAINBASE_SMOKE_SECRET_ACCESS_KEY` for the smoke command.
   The service's `PLAINBASE_S3_*` settings are separate. For AWS S3, also set
   `PLAINBASE_SMOKE_ADDRESSING=virtual-host`.

   Record green runs in the [platform table](deploy/object-storage.md#platform-support-honestly).
   The Linux x64 R2 smoke remains owner-deferred and advisory. The AWS check still needs to confirm
   conditional writes and that `encoding-type=url` encodes spaces as `%20`. The `list-decode-get`
   probe checks the decoded key with a GET, and cleanup independently re-lists the prefix to check
   for survivors. See [ADR-0010](decisions/0010-object-storage-backend.md).
2. **Run `scripts/ops/cloud-startup-budget.sh` against a real, prefix-scoped R2 corpus of about 1,000
   pages.** The strict bounds are warm under 3 s and cold under 10 s. Follow the seeding recipe in
   the script header and verify the corpus-size preflight. The script accepts
   `PLAINBASE_BUDGET_OBJECT_COUNT` to declare the seeded count without a bucket round trip.
3. **Rehearse content restore and bundle-history restore** if the release touched storage, Git or
   disaster-recovery paths. Follow the [object-mode DR drills](operating-plainbase.md#object-mode-dr-drills-operator-recipes)
   and refresh each runbook record with the date, provider and observed result.

## Architecture

The Rust workspace in [`server/`](../server/) separates the domain from configuration,
persistence and transport. The CLI crate composes the server and offline commands. Both REST and MCP
call the same guarded application facades. See the [crate map](backend-architecture.md) and
[engineering rules](agents/engineering.md) for the authority and dependency boundaries.
