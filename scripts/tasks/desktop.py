#!/usr/bin/env python3
"""Checks, tests or bundles the desktop shell in desktop/ with the server-rs toolchain and release executable.

Usage: desktop.py pins|check|build

`pins` runs anywhere. `check` and `build` need Apple Silicon macOS and the executable rust:release builds, which
they stage as the bundle's sidecar before any Cargo call, since tauri-build refuses to run without it.
"""

from __future__ import annotations

import sys

if sys.version_info < (3, 11, 4):
    sys.exit(f"Plainbase build tasks need Python 3.11.4 or newer; found {sys.version.split()[0]}.")

import os
import platform
import shutil
import signal
import subprocess
import tomllib
from pathlib import Path
from typing import Any

import cargo
import release_binary

DESKTOP = cargo.ROOT / "desktop"
TAURI_CLI = "tauri-cli 2.13.0"
TEST_TIMEOUT_SECONDS = 300
# A test that forgets env_clear() fails on these instead of reaching live state.
POISON = {"DATA_DIR": "/dev/null/poison", "CONTENT_DIR": "/dev/null/poison", "PLAINBASE_PORT": "poison"}


def _toml(path: Path) -> dict[str, Any]:
    with path.open("rb") as file:
        return tomllib.load(file)


def pins() -> None:
    """Fails unless desktop/ uses the server-rs toolchain, rust-version and release version."""
    if _toml(DESKTOP / "rust-toolchain.toml") != _toml(cargo.WORKSPACE / "rust-toolchain.toml"):
        cargo.fail("desktop/rust-toolchain.toml must equal server-rs/rust-toolchain.toml")
    server = _toml(cargo.WORKSPACE / "Cargo.toml")["workspace"]["package"]
    desktop = _toml(DESKTOP / "Cargo.toml")["package"]
    for key in ("rust-version", "version"):
        if desktop.get(key) != server[key]:
            cargo.fail(f"desktop/Cargo.toml has {key} {desktop.get(key)!r}; the server-rs workspace has {server[key]!r}")


def _host(rustc: str) -> str:
    # From desktop/, so a rustup proxy picks the pinned toolchain.
    result = subprocess.run([rustc, "-vV"], cwd=DESKTOP, capture_output=True, text=True)
    if result.returncode != 0:
        cargo.fail(f"{rustc} -vV failed with exit {result.returncode}: {result.stderr.strip()}")
    for line in result.stdout.splitlines():
        if line.startswith("host: "):
            return line.removeprefix("host: ")
    cargo.fail(f"{rustc} -vV reported no host triple")


def _stage(host: str) -> Path:
    binary = release_binary.binary_path().resolve()
    if not binary.is_file():
        cargo.fail(f"{binary} does not exist. Run mise run rust:release.")
    sidecar = DESKTOP / "binaries" / f"plainbase-{host}"
    sidecar.parent.mkdir(exist_ok=True)
    # A fresh mtime makes tauri-build recopy it, even when the release binary is older than the last copy.
    shutil.copy(binary, sidecar)
    return binary


def _env(rustc: str, **extra: str) -> dict[str, str]:
    environment = dict(os.environ, RUSTC=rustc, CARGO_TARGET_DIR=str(DESKTOP / "target"), **extra)
    # main() admits only the host triple here, and Cargo moves output under target/<triple> for any
    # explicit target. A Cargo build.target setting still moves it; build() then finds no bundle.
    environment.pop("CARGO_BUILD_TARGET", None)
    return environment


def _cargo(rustc: str, *args: str) -> None:
    cargo.check(subprocess.run(["cargo", *args], cwd=DESKTOP, env=_env(rustc), text=True))


def _test(rustc: str, binary: Path) -> None:
    environment = _env(rustc, PLAINBASE_DESKTOP_TEST_SERVER=str(binary), **POISON)
    # Its own process group, so the timeout also reaches servers the tests started.
    tests = subprocess.Popen(["cargo", "test", "--locked"], cwd=DESKTOP, env=environment, start_new_session=True)
    try:
        code = tests.wait(timeout=TEST_TIMEOUT_SECONDS)
    except subprocess.TimeoutExpired:
        code = None
    finally:
        if tests.poll() is None:
            os.killpg(tests.pid, signal.SIGKILL)
            tests.wait()
    if code is None:
        cargo.fail(f"desktop tests exceeded {TEST_TIMEOUT_SECONDS} s")
    if code != 0:
        cargo.fail(f"cargo test --locked failed with exit {code}", code)


def check(rustc: str, binary: Path) -> None:
    _cargo(rustc, "fmt", "--all", "--check")
    _cargo(rustc, "clippy", "--locked", "--all-targets", "--", "-D", "warnings")
    _cargo(rustc, "build", "--locked")
    # Compiles the tests first, so only their run is under the timeout.
    _cargo(rustc, "test", "--locked", "--no-run")
    _test(rustc, binary)


def build(rustc: str) -> None:
    _, report = cargo._version("tauri")
    if report != TAURI_CLI:
        cargo.fail(f"Expected {TAURI_CLI} from mise.toml; tauri --version gave: {report}")
    # Flushed, so it precedes tauri's output when stdout is a pipe.
    print(report, flush=True)
    app = DESKTOP / "target" / "release" / "bundle" / "macos" / "Plainbase.app"
    # Removed first, so a bundle written elsewhere cannot leave an old one here to pass the check.
    if app.exists():
        shutil.rmtree(app)
    cargo.check(
        subprocess.run(
            ["tauri", "build", "--bundles", "app", "--ci", "--", "--locked"],
            cwd=DESKTOP,
            env=_env(rustc),
            text=True,
        )
    )
    for name in ("plainbase-desktop", "plainbase"):
        if not (app / "Contents" / "MacOS" / name).is_file():
            cargo.fail(f"{app} has no Contents/MacOS/{name}. A Cargo build.target setting moves the bundle.")
    print(app)


def main() -> None:
    if len(sys.argv) != 2 or sys.argv[1] not in ("pins", "check", "build"):
        cargo.fail("Usage: desktop.py pins|check|build", 2)
    pins()
    if sys.argv[1] == "pins":
        return
    if sys.platform != "darwin" or platform.machine() != "arm64":
        cargo.fail(f"The desktop shell builds only on Apple Silicon macOS, not {sys.platform}/{platform.machine()}")
    rustc = cargo.checked_rustc()
    host = _host(rustc)
    if host != "aarch64-apple-darwin":
        cargo.fail(f"{rustc} has host {host}, not aarch64-apple-darwin. Install the arm64 Rust toolchain, not an Intel one under Rosetta.")
    target = os.environ.get("CARGO_BUILD_TARGET")
    if target and target != host:
        cargo.fail(f"CARGO_BUILD_TARGET is {target}, but the desktop tasks build only for the host, {host}. Unset it.")
    binary = _stage(host)
    if sys.argv[1] == "check":
        check(rustc, binary)
    else:
        build(rustc)


if __name__ == "__main__":
    main()
