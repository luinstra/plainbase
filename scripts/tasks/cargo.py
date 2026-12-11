#!/usr/bin/env python3
"""Runs one Cargo command in server-rs with the pinned toolchain and the frontend dist it embeds.

Usage: cargo.py --dist fixture|production <cargo subcommand> [args...]

By convention, every server-rs Cargo call in mise.toml and scripts/tasks goes through this file, plus the desktop
lockfile check in rust:lint, so each one gets the toolchain check and the build environment. Desktop builds and
tests go through desktop.py.
"""

from __future__ import annotations

import sys

if sys.version_info < (3, 11, 4):
    sys.exit(f"Plainbase build tasks need Python 3.11.4 or newer; found {sys.version.split()[0]}.")

import os
import re
import subprocess
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parents[2]
WORKSPACE = ROOT / "server-rs"
DISTS = {
    "fixture": WORKSPACE / "crates" / "plainbase-testkit" / "fixtures" / "frontend",
    "production": ROOT / "frontend" / "dist",
}

_checked_rustc: str | None = None


def fail(message: str, code: int = 1) -> NoReturn:
    print(message, file=sys.stderr)
    sys.exit(code)


def _version(tool: str) -> tuple[str | None, str]:
    try:
        result = subprocess.run([tool, "--version"], cwd=WORKSPACE, capture_output=True, text=True)
    except OSError as error:
        return None, f"could not start {tool} ({error})"
    report = result.stdout.strip()
    if result.returncode != 0:
        return None, f"exit {result.returncode} ({result.stderr.strip()})"
    words = report.split()
    return (words[1] if len(words) > 1 else None), report


def checked_rustc() -> str:
    """Returns the compiler to export as RUSTC after checking it and Cargo against rust-toolchain.toml."""
    global _checked_rustc
    if _checked_rustc is None:
        pin = WORKSPACE / "rust-toolchain.toml"
        match = re.search(r'^\s*channel\s*=\s*"([^"]+)"\s*(?:#.*)?$', pin.read_text(encoding="utf-8"), re.MULTILINE)
        if match is None:
            fail(f"Cannot read the Rust toolchain channel from {pin.name}")
        channel = match.group(1)
        rustc = os.environ.get("RUSTC") or "rustc"
        rustc_version = _version(rustc)
        cargo_version = _version("cargo")
        if rustc_version[0] != channel or cargo_version[0] != channel:
            fail(
                f"Expected rustc and cargo {channel} from {pin.name}. "
                f"Found rustc --version: {rustc_version[1]} and cargo --version: {cargo_version[1]}.",
            )
        _checked_rustc = rustc
    return _checked_rustc


def run(dist: str, args: list[str], capture: bool = False) -> subprocess.CompletedProcess[str]:
    """Runs Cargo and returns the result; `capture` collects stdout while stderr still streams."""
    frontend_dist = DISTS[dist]
    if not frontend_dist.is_dir():
        fail(f"Frontend dist {frontend_dist} does not exist")
    rustc = checked_rustc()
    # --locked goes right after the subcommand so it always lands before a `--`.
    flags = [] if args[0] == "fmt" else ["--locked"]
    command = ["cargo", args[0], *flags, *args[1:]]
    environment = dict(
        os.environ,
        CFLAGS="-ffp-contract=off",
        PLAINBASE_FRONTEND_DIST=str(frontend_dist),
        # Pins the checked compiler, so a Cargo build.rustc setting cannot swap in another one.
        RUSTC=rustc,
    )
    # option_env! would stamp an empty string as the version, so empty means unset.
    if not environment.get("PLAINBASE_RELEASE_VERSION"):
        environment.pop("PLAINBASE_RELEASE_VERSION", None)
    return subprocess.run(
        command,
        cwd=WORKSPACE,
        env=environment,
        stdout=subprocess.PIPE if capture else None,
        text=True,
    )


def check(result: subprocess.CompletedProcess[str]) -> subprocess.CompletedProcess[str]:
    if result.returncode != 0:
        fail(f"{' '.join(result.args)} failed with exit {result.returncode}", result.returncode)
    return result


def main() -> None:
    if len(sys.argv) < 4 or sys.argv[1] != "--dist" or sys.argv[2] not in DISTS:
        fail("Usage: cargo.py --dist fixture|production <cargo subcommand> [args...]", 2)
    check(run(sys.argv[2], sys.argv[3:]))


if __name__ == "__main__":
    main()
