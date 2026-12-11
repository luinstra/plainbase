# Plainbase project guidance

Plainbase is filesystem-native, agent-native documentation software. User-owned content files are
authoritative; the application must not become a second authority for their content.

This is the canonical project instruction file for every coding harness. `CLAUDE.md` only imports it.
The linked documents are instructions, not automatically expanded imports: **open the applicable
documents before doing the work**.

| When | Read |
| --- | --- |
| Every task | [Workflow and evidence](docs/agents/workflow.md) |
| Code, architecture, dependencies, storage or configuration | [Engineering rules](docs/agents/engineering.md) |
| Code changes, tests, builds or verification claims | [Verification](docs/agents/verification.md) |
| UI and reader navigation | [UI handoff and owner decisions](docs/design/handoff-v2/README.md), [engineering rules](docs/agents/engineering.md) |
| Desktop shell (`desktop/`) | [Desktop README](desktop/README.md), [verification](docs/agents/verification.md) |
| Release preparation or tagging | [Release preparation](docs/DEVELOPMENT.md#release-preparation) |
| Harness setup or missing instructions | [Harness compatibility](docs/agents/harnesses.md) |

## Rules to keep in view

- Preserve unrelated changes and other sessions' work. Use the branch/worktree agreed with the owner;
  isolate concurrent work. Do not reset, stash or clean changes you do not own.
- Commit and push only when authorized. Every commit needs DCO sign-off (`git commit -s`), including
  delegated commits. Use conventional messages and one logical concern per commit.
- Server dependencies default to no. Give a reason for any Cargo addition.
- Run frontend tests through the mise tasks, never raw Vitest/Playwright/npm commands.
- Server, offline commands and the desktop app's local mode default to `$HOME/.plainbase`; the
  desktop app creates `plainbase.toml` there on first run. Use explicit disposable state/content for
  development launches; do not disturb a live instance.
- Trace a test's real input and assertion, or run it, before claiming it proves a behavior. An approved
  plan, successful compilation, skipped task or historical CI run is not execution evidence.
- Re-pinning a deliberately flipped test is RED-first, one rule at a time, especially when it records
  a past crash. Observe the intended failure before changing its expected result.
- Run shell commands separately; do not chain them with `&&` or `;`. Prefer `rg` for searches.

## Required workflow and verification

This summary intentionally repeats the critical rules from the workflow and verification guides so
they are present in automatically loaded context. Keep both copies synchronized when policy changes;
the summary does not relax the detailed requirements.

Run the default implementation chunk loop **without being asked**: Crew measure-twice (plan/advisor
review) -> Crew build (executor/advisor verification) -> verification gates -> commit only when
authorized. Fix validated minor build findings by default; resolve blocking findings before proceeding.
Read [workflow details](docs/agents/workflow.md) for scope, host capabilities and review escalations.

- The code-change floor is `mise run build`. It includes the frontend build and tests plus Cargo
  formatting, Clippy and workspace tests through `mise run rust`.
- Changes under `server-rs/` also require `mise run rust:dist-check`.
- Changes under `desktop/`, to `plainbase-config` or the path crates it depends on, or to
  `server-rs/Cargo.toml` or `server-rs/rust-toolchain.toml` also require `mise run desktop:check` on
  Apple Silicon macOS; a dependency change in those crates' manifests also needs
  `cargo update --workspace` from `desktop/`. The desktop tests also exercise `serve` at run time
  (its `Responding at` startup line, plain log format and `/healthz` response), so changes there
  also need `mise run desktop:check`. `desktop/Cargo.toml` repeats the exact indexmap, rustix,
  signal-hook, tempfile and toml_edit pins, so bumping one of those in server-rs needs the same
  edit in `desktop/Cargo.toml`, then `cargo update --workspace` from `desktop/`. CI catches desktop
  toolchain pin, version and lockfile drift and checks `desktop/deny.toml`, never a compile break.
- In a nested worktree under `.worktrees/` or `.claude/worktrees/`, set `MISE_CEILING_PATHS` to that
  parent directory, or mise also loads the main checkout's config and can build the main checkout.

## Project map

- [Project language and glossary](CONTEXT.md)
- [Development](docs/DEVELOPMENT.md), [contributing and DCO](CONTRIBUTING.md)
- [Backend architecture](docs/backend-architecture.md), [architecture decisions](docs/decisions/README.md)
- [Configuration](docs/configuration.md), [operating Plainbase](docs/operating-plainbase.md)
- [HTTP API](docs/http-api.md), [agent workflow](docs/http-agent-workflow.md), [theming](docs/theming.md)

Local Crew plans, when present, live under `.crew/plans/`. The original master plan is
`.crew/plans/draft-implementation-plans-to-get-plainbase-design.md` (architecture sections 4-5,
packages 5.8, theming 5.9). These gitignored files record rationale and task agreements; reconcile
them with current source and committed docs. Their absence in a fresh clone is expected.
