#!/usr/bin/env python3
"""Runs the Playwright smoke against PLAINBASE_SMOKE_BINARY, or a fresh rust:release build when it is unset.

Arguments pass to Playwright unchanged, so one argument may contain spaces.
"""

from __future__ import annotations

import sys

if sys.version_info < (3, 11, 4):
    sys.exit(f"Plainbase build tasks need Python 3.11.4 or newer; found {sys.version.split()[0]}.")

import os
import subprocess

import cargo
import release_binary


def main() -> None:
    binary = os.environ.get("PLAINBASE_SMOKE_BINARY")
    # Set but empty is refused too, rather than silently rebuilding.
    if binary is not None:
        if not os.path.isabs(binary):
            cargo.fail(f"PLAINBASE_SMOKE_BINARY must be an absolute executable path; got {binary!r}")
        source = "PLAINBASE_SMOKE_BINARY, not rebuilt"
    else:
        build = subprocess.run(["mise", "run", "rust:release"], cwd=cargo.ROOT)
        if build.returncode != 0:
            cargo.fail(f"mise run rust:release failed with exit {build.returncode}", build.returncode)
        binary = str(release_binary.binary_path())
        source = "rebuilt by rust:release"
    # Printed so a stale exported override is visible in the log.
    print(f"Smoke binary: {binary} ({source})", flush=True)
    smoke = subprocess.run(
        ["npm", "run", "smoke", "--", *sys.argv[1:]],
        cwd=cargo.ROOT / "frontend",
        env=dict(os.environ, PLAINBASE_SMOKE_BINARY=binary),
    )
    sys.exit(smoke.returncode)


if __name__ == "__main__":
    main()
