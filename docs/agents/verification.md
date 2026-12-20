# Verification

Read before code changes, tests or build-result claims. Run mise tasks from the target worktree.
[Development](../DEVELOPMENT.md) covers setup, including `MISE_CEILING_PATHS` for nested worktrees, and
disposable state; [`mise.toml`](../../mise.toml) and [CI](../../.github/workflows/ci.yml) are the
executable reference.

## Required code-change gates

1. Run `mise run build`. It runs the frontend build and tests, plus `mise run rust` for
   Cargo formatting, Clippy with warnings denied, and workspace tests. See
   [the Rust toolchain setup](../DEVELOPMENT.md#building).
2. For changes under `server/`, also run `mise run rust:dist-check`. It checks
   the production frontend bundle and shell and runs a smoke against the release executable.
3. Changes under `desktop/`, to `plainbase-config` or the path crates it depends on, or to
   `server/Cargo.toml` or `server/rust-toolchain.toml` also require `mise run desktop:check` on
   Apple Silicon macOS; a dependency change in those crates' manifests also needs
   `cargo update --workspace` from `desktop/`. The desktop tests also exercise `serve` at run time
   (its `Responding at` startup line, plain log format and `/healthz` response), so changes there
   also need `mise run desktop:check`. `desktop/Cargo.toml` repeats the exact indexmap, rustix,
   signal-hook, tempfile and toml_edit pins, so bumping one of those in `server/` needs the same
   edit in `desktop/Cargo.toml`, then `cargo update --workspace` from `desktop/`. CI catches desktop
   toolchain pin, version and lockfile drift and checks `desktop/deny.toml`, never a compile break.
   See the [desktop README](../../desktop/README.md).
4. Changes to the file watchers in `plainbase-fs` or to `plainbase-fsevents` also require
   `mise run rust:test-native-watch` on macOS. `rust:test` leaves those live-event tests out there;
   see [building](../DEVELOPMENT.md#building).
5. Run the relevant additional integration, browser or operating checks for the changed contract.

Documentation-only changes need a content, link and scope review. Changes that alter executable
behavior need the applicable code gates.

## Prove execution, not just discovery

A zero exit, a skipped task and missing counts do not establish a fresh run. Build and test tasks
never skip; only the npm install is skipped while its inputs are unchanged. Retain the unfiltered
output. Do not reuse historical test counts.

For `rust:dist-check`, check the production-bundle test results and the release
executable smoke result. Confirm Vitest and browser summaries show the requested files and tests.
A delegate's claimed pass needs its command, worktree/revision, exit result and relevant summary.
Check actual PR checks before describing a PR as mergeable; after merging, inspect the separate
push-triggered `main` workflow when merge delivery is in scope.

## Test design

- Freeze exact values for realistic and adversarial inputs; use safety/determinism/normalization
  invariants for benign rare Unicode. Assert cross-platform properties, not APFS-specific detector
  behavior such as inode reuse. Attackers control adversarial inputs, so rarity is no defense.
- When fixing parsers, use a real parser as a test-only differential oracle where appropriate.
  Expand the generator when a review finds an untested class, not just a single golden case.
- Auth changes need enforced-mode coverage (`builtin`/`proxy` as applicable). A smoke run with
  `auth.mode=off` cannot prove authorization. Inspect current CI and fixtures rather than assuming
  their auth mode from old notes.

## Frontend: run checks through mise

Never run raw `vitest`, `playwright`, npm, or `node_modules/.bin/*` for project verification.

| Purpose | Command |
| --- | --- |
| One Vitest file | `mise run frontend:test src/__tests__/<file>` |
| Full Vitest suite, including token discipline | `mise run frontend:test` |
| Type check and production bundle | `mise run frontend:build` |
| Real-server Playwright smoke | `mise run frontend:smoke` |

Without arguments, `frontend:test` runs the full suite, including the token-discipline test. With a
file filter, only matching tests run. `frontend:test` alone does not run the type check that
`frontend:build` provides. The smoke suite is separate from `build`, downloads Chromium on first use
and includes headed caret tests. On headless Linux use `xvfb-run -a mise run frontend:smoke`. By
default the task runs `mise run rust:release` and launches that executable. Set
`PLAINBASE_SMOKE_BINARY=/absolute/path/to/plainbase` to use a different executable without a rebuild;
the task prints which binary it used.

Arguments after a task name reach Vitest or Playwright unchanged, one argument each, so a value may
contain spaces. No `--` separator is needed, except before `-h` or `--help`: mise answers those with
the task's own help, and it drops the first `--` it sees.

For discussion auth caret checks (display required):

```sh
mise run frontend:smoke discussions-auth.spec.ts --project=auth-caret
```

For the headless review auth smoke:

```sh
mise run frontend:smoke review.spec.ts --project=auth
```
