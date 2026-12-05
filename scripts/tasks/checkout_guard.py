#!/usr/bin/env python3
"""Fails when mise was started in a nested git checkout but is running the enclosing checkout's tasks.

mise walks up from the working directory to find mise.toml, so a nested worktree whose branch has no mise.toml
inherits the enclosing checkout's tasks, which then build the enclosing tree. A run from a subdirectory of the
same checkout passes. A run that found this config through `mise --cd` from outside it is not checked, because
mise reports the directory it started in, not the --cd target.
"""

from __future__ import annotations

import sys

if sys.version_info < (3, 11, 4):
    sys.exit(f"Plainbase build tasks need Python 3.11.4 or newer; found {sys.version.split()[0]}.")

import os
import subprocess
from pathlib import Path

import cargo


def main() -> None:
    started = os.environ.get("MISE_ORIGINAL_CWD")
    if not started:
        return
    root = Path(os.environ.get("MISE_CONFIG_ROOT") or cargo.ROOT).resolve()
    started_path = Path(started).resolve()
    if not started_path.is_relative_to(root):
        return
    try:
        result = subprocess.run(["git", "-C", str(started_path), "rev-parse", "--show-toplevel"], capture_output=True, text=True)
    except OSError:
        return
    # Not a git checkout (a source archive, or git refused the directory): nothing to compare.
    if result.returncode != 0:
        return
    checkout = Path(result.stdout.strip()).resolve()
    if checkout != root:
        # A ceiling at the enclosing root also hides that root's own mise.toml, so only a per-shell variable is safe then.
        if checkout.parent == root:
            advice = f"set MISE_CEILING_PATHS={root} in this checkout's shell only, not globally"
        else:
            advice = f"set ceiling_paths in your global mise config, or MISE_CEILING_PATHS, to {checkout.parent}"
        cargo.fail(
            f"mise was started in {started_path}, inside the git checkout {checkout}, but is running the tasks of "
            f"{root}, which would build that tree instead. A nested checkout without its own mise.toml inherits the "
            f"enclosing one. To stop that, {advice}.",
        )


if __name__ == "__main__":
    main()
