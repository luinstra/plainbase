# 17. TOML configuration with a one-time converter at the 0.8 cutover

- **Status:** Accepted. Supersedes [ADR-0009](0009-hocon-config-file-not-yaml.md).
- **Date:** 2026-11-29
- **Deciders:** luinstra

## Context

Plainbase 0.8 replaces the Kotlin server with Rust. Operators need editable configuration with
comments, ordered root declarations and environment overrides. They also need to switch back to
the previous release without changing the application database or losing the configuration it reads.

## Decision

TOML provides typed values, comments and tables without carrying a HOCON loader into the server.
Use it for `DATA_DIR/plainbase.toml` and `DATA_DIR/roots.toml`. Operators edit `plainbase.toml`.
The root CLI maintains `roots.toml` and publishes changes atomically. The loader reads operator
roots before CLI-managed roots and preserves declaration order within each file. Environment
variables keep their names and take precedence over file values. The TOML filenames and encoding
update the file conventions for [root management](0011-multi-root-document-directories.md) and
[theme selection](0014-custom-themes-are-css-definitions-selected-from-data-dir.md).

Convert legacy HOCON offline at cutover with `scripts/convert-config.py`, shipped as
`plainbase-convert-config.py`. The converter leaves the legacy files intact and refuses ambiguous
or unsupported conversions. When both formats exist for the same file, the Rust loader uses TOML
and warns that it ignored the legacy file. When only legacy config exists, it asks for conversion
before starting.

## Consequences

The two releases can share application state during an offline switch. Their config files are
independent. Carry config changes across formats deliberately before switching. Includes and
substitutions that depend on external HOCON inputs need operator review at cutover. The
[upgrade and rollback guide](../operating-plainbase.md#upgrading-to-08-and-rolling-back) describes the
converter and the switch in both directions.
