# 9. The config file is HOCON (`plainbase.conf`), not YAML, layered under env

- **Status:** Superseded by [ADR-0017](0017-toml-config-at-cutover.md) in Plainbase 0.8
- **Date:** 2026-06-20
- **Deciders:** luinstra

## Context

Auth adds settings for mode, trusted-proxy CIDRs, the insecure-bind override, session TTL, login rate
limiting, password-login disablement and public origin. At the time of this decision,
`PlainbaseConfig` read environment variables alone. The proposed file layer used YAML with
environment variables taking precedence. The runtime constraints made YAML a poor fit.

- **YAML at runtime is a new dependency.** `org.yaml:snakeyaml` is in the catalog **`testImplementation`-only**,
  for differential tests. Serving YAML config would require a runtime parser, a new allowlist
  entry and native compatibility verification.
- **HOCON is already on the runtime classpath, for free.** `com.typesafe:config` is allowlisted
  and already used with Ktor. A HOCON config file therefore adds
  **zero new runtime dependency** and respects the dependency-discipline gate.
- **HOCON fits the need better than YAML or JSON.** It is the idiomatic Ktor config format (Ktor's own
  `application.conf` is HOCON), supports comments and `include`, and has built-in
  **env-var substitution** (`${?PLAINBASE_HOST}`), which directly serves the "lots of knobs, env should still
  win/override" requirement. JSON (native-proven via kotlinx.serialization) was rejected for config because it
  has no comments and is hostile to hand-editing.

The constraint "serialization is kotlinx.serialization only" is about **wire/DTO serialization** (the Jackson/
Gson ban); reading typed config keys via Typesafe Config's `Config` API (`config.getString("auth.mode")`) is
config parsing, not wire serialization, and involves no reflection on app types.

## Decision

**The Plainbase config file is HOCON, named `DATA_DIR/plainbase.conf`, read via the already-present
`com.typesafe:config`.** Precedence is **env-always-wins**: the file supplies values, environment variables
override them (12-factor). `ConfigLoader.fromEnv()` remains the env-only fast path for the native spike only; every
DATA_DIR-sharing CLI (`admin`, `reindex`, `adopt`) and `serve` read `plainbase.conf` through
`ConfigLoader.loadForCommand` (which wraps `ConfigLoader.fromEnvAndFile` plus the ConfigException/IAE stderr+exit(1)
funnel) so their file-configured decisions (`auth.mode`, `storage.backend`) match for the same DATA_DIR -
e.g. a file-only `storage.backend=object` is never read as `local`, and a file-configured
`auth.mode=builtin` is visible to the setup-token path `admin` drives. `ConfigLoader.loadForCommand`
owns this command-loading funnel.
**Secrets stay in the environment, never the committed file.** Values are read through Typesafe Config's typed
getters (no reflection on app types). At the time of the decision, Ktor used Typesafe Config
programmatically. The on-disk file-parse path still required verification in a native image.

## Consequences

**Positive**

- Zero new runtime dependency; the native bet is untouched (no YAML parser, no new reflection surface).
- Env-substitution + env-override come built in, directly answering the auth-config-knob explosion.
- Honors the existing "snakeyaml is test-only" stance and the dependency-discipline gate.
- Comments and `include` make the config file easier to maintain by hand.

**Trade-offs**

- HOCON is less universally familiar than YAML to some operators; mitigated by shipping a commented reference
  `plainbase.conf` in the docs.

**Reversibility is high.** The file format is an implementation detail of the loader behind
`PlainbaseConfig`'s construction path. Switching formats later (or supporting multiple) is a localized
change with no domain or contract impact.
