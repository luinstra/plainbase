# Contributing to Plainbase

Thanks for your interest! Plainbase is young and small, so the rules below are
short - but they are enforced by CI, so reading them first will save your PR a
round trip.

## Before you start

For anything beyond a typo or small fix, please open an issue first and
describe what you want to change. Plainbase has strong architectural
constraints (below), and a short conversation up front beats a rejected PR.

## Sign your commits (DCO)

Plainbase uses the [Developer Certificate of Origin](https://developercertificate.org/).
By signing off you certify that you wrote the change (or otherwise have the
right to submit it) under the project's Apache-2.0 license. You keep your
copyright.

Add a sign-off to every commit:

```sh
git commit -s
```

which appends a `Signed-off-by: Your Name <you@example.com>` line. PRs with
unsigned commits fail the DCO check and can't merge.

## Ground rules the build enforces

- **Verification floor:** `mise run build` must pass (frontend build and
  tests, Rust formatting, Clippy and tests). Changes under `server-rs/` also
  need `mise run rust:dist-check`. Changes under `desktop/`, to
  `plainbase-config` or the path crates it depends on, or to
  `server-rs/Cargo.toml` or `server-rs/rust-toolchain.toml` also need
  `mise run desktop:check` on Apple Silicon macOS. The desktop tests also
  exercise `serve` at run time (its `Responding at` startup line, plain log
  format and `/healthz` response), so changes there also need
  `mise run desktop:check`. See the [desktop README](desktop/README.md).
- **Server dependencies default to NO.** Give a reason for any Cargo
  addition. CI checks the dependency policy of both Cargo workspaces with
  `cargo-deny` (`server-rs/deny.toml` and `desktop/deny.toml`).
- **Formatting:** rustfmt (`cargo fmt --all` in `server-rs/`). The build fails
  on formatting drift, so let the tool do the arguing.
- **Commits:** conventional style (`feat:`, `fix:`, `docs:`, `chore:`, ...),
  one logical concern per commit.

## Architecture in one paragraph

Hexagonal: `domain/` holds models, ports, and services and imports no
framework; `frameworks/` holds adapters grouped by technology. Ports are named
naturally (`XxxProvider`, `ContentStore`), implementations as `<Tech><Port>`.
When in doubt, imitate the cleanest surrounding code.

## Licensing

Plainbase is [Apache-2.0](LICENSE). The Plainbase name and logo are covered by
the [trademark policy](TRADEMARK.md).
