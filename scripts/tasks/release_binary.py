#!/usr/bin/env python3
"""Builds the Plainbase release executable with the production frontend and prints its path."""

from __future__ import annotations

import sys

if sys.version_info < (3, 11, 4):
    sys.exit(f"Plainbase build tasks need Python 3.11.4 or newer; found {sys.version.split()[0]}.")

import json
import os
from pathlib import Path

import cargo

TARGET_DIR = cargo.WORKSPACE / "target"


def binary_path() -> Path:
    """The one path the release lands at, so consumers never parse build output."""
    triple = os.environ.get("CARGO_BUILD_TARGET")
    return (TARGET_DIR / triple if triple else TARGET_DIR) / "release" / "plainbase"


def main() -> None:
    triple = os.environ.get("CARGO_BUILD_TARGET")
    args = [
        "build", "--release", "-p", "plainbase-cli",
        # An explicit --target-dir overrides CARGO_TARGET_DIR, so the binary path stays deterministic.
        "--target-dir", str(TARGET_DIR),
        "--message-format=json-render-diagnostics",
    ]
    if triple:
        args += ["--target", triple]
    result = cargo.check(cargo.run("production", args, capture=True))
    binary = binary_path()
    # Cargo may pick a different target from user config while an older binary still exists here.
    built = []
    for line in result.stdout.splitlines():
        if line.startswith("{"):
            message = json.loads(line)
            if isinstance(message, dict) and isinstance(message.get("executable"), str):
                built.append(Path(message["executable"]).resolve())
    if built != [binary.resolve()] or not binary.is_file():
        reported = ", ".join(str(path) for path in built)
        cargo.fail(f"Expected Cargo to build {binary}, but it reported [{reported}]. Check CARGO_BUILD_TARGET and Cargo build.target.")
    print(binary)


if __name__ == "__main__":
    main()
