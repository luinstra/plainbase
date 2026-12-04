# Verification

Read before code changes, tests or build-result claims. Use Gradle from the target worktree.
[Development](../DEVELOPMENT.md) covers setup and disposable state; build logic and
[CI](../../.github/workflows/ci.yml) are the executable reference.

## Required code-change gates

1. Run `./gradlew build`. It runs the frontend build and tests, plus `:server-rs:cargoCheck` for
   Cargo formatting, Clippy with warnings denied, and workspace tests. See
   [the Rust toolchain setup](../DEVELOPMENT.md#building).
2. For changes under `server-rs/`, also run `./gradlew :server-rs:productionDistCheck`. It checks
   the production frontend bundle and shell and runs a smoke against the release executable.
3. Run the relevant additional integration, browser or operating checks for the changed contract.

Documentation-only changes need a content, link and scope review. Changes that alter executable
behavior need the applicable code gates.

## Prove execution, not just discovery

`BUILD SUCCESSFUL`, `SKIPPED`, cached output and missing counts do not establish a fresh run. If
fresh execution is required and caching obscures it, rerun deliberately with
`--rerun-tasks --console=plain` and retain the unfiltered output. Do not reuse historical test counts.

For `:server-rs:productionDistCheck`, check the production-bundle test results and the release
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

## Frontend: use Gradle's managed Node toolchain

Never run raw `vitest`, `playwright`, npm, or `node_modules/.bin/*` for project verification.

| Purpose | Command |
| --- | --- |
| One Vitest file | `./gradlew :frontend:vitestFile -PtestFile=src/__tests__/<file>` |
| Full Vitest suite, including token discipline | `./gradlew :frontend:npmTest` or `./gradlew :frontend:vitestFile` |
| Type check and production bundle | `./gradlew :frontend:build` |
| Real-server Playwright smoke | `./gradlew :frontend:smokeTest` |

Without `-PtestFile`, `vitestFile` runs the same full suite as `npmTest`, including the token-discipline
test. With a file filter, only matching tests run. `npmTest` always runs; it is never up-to-date cached.
`npmTest` alone does not run the type check that `:frontend:build` provides. The smoke suite is
separate from `build`, downloads Chromium on first use and includes headed caret tests. On headless
Linux use `xvfb-run -a ./gradlew :frontend:smokeTest`. By default the task launches the Rust
executable produced by `:server-rs:releaseBinary`. Pass `-PsmokeBinary=/absolute/path/to/plainbase`
to use a different executable.

For discussion auth caret checks (display required):

```sh
./gradlew :frontend:smokeTest -PsmokeArgs='discussions-auth.spec.ts --project=auth-caret' --console=plain
```

For the headless review auth smoke:

```sh
./gradlew :frontend:smokeTest -PsmokeArgs='review.spec.ts --project=auth' --console=plain
```
