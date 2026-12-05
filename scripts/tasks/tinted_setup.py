#!/usr/bin/env python3
"""Sets up the pinned Tinted builder and scheme corpus, and runs the offline Tinted template check.

Usage: tinted_setup.py corpus|check

  corpus  sets up only the scheme corpus, which works on hosts the builder pin does not cover.
  check   sets up the builder and the corpus, then runs the Tinted vitest suite against them.

The builder is a GPL-3.0 tool executed at build time, never bundled.
"""

from __future__ import annotations

import sys

if sys.version_info < (3, 11, 4):
    sys.exit(f"Plainbase build tasks need Python 3.11.4 or newer; found {sys.version.split()[0]}.")

import hashlib
import os
import platform
import shutil
import stat
import subprocess
import tarfile
import tempfile
import urllib.request
from pathlib import Path
from typing import Callable, NoReturn

BUILDER_VERSION = "0.21.0"
SCHEMES_COMMIT = "3ac91137e879502c442ab89ba0f1a98077d0da9d"
CORPUS_CONTENT_SHA256 = "7560e34476b715f801ebb8f1e23db03045a6d77ae05d3ecd1dcd7ebb01975ca8"
BUILDER_PINS = {
    "macos-arm64": ("aarch64-apple-darwin", "b8fee54cea95ff7631bfb9e7175a733d99c6131348146ff3932cbc67479eadf0"),
    "linux-x64": ("x86_64-unknown-linux-musl", "89fd095b63a7be8190e1d3e2b3162340f8f09da9851909683cf412ad3164f66b"),
    "linux-arm64": ("aarch64-unknown-linux-gnu", "1cd31a16104d69248766a71641bbd43802a1327e0aeba339db9f182553834a3a"),
}
DOWNLOAD_TIMEOUT_SECONDS = 120

FRONTEND = Path(__file__).resolve().parents[2] / "frontend"
TINTED = FRONTEND / "build" / "tinted"
DOWNLOADS = TINTED / "downloads"


def fail(message: str) -> NoReturn:
    print(message, file=sys.stderr)
    sys.exit(1)


def builder_pin() -> tuple[str, str]:
    system, machine = platform.system(), platform.machine()
    if system == "Darwin" and machine == "arm64":
        return BUILDER_PINS["macos-arm64"]
    if system == "Linux" and machine in ("amd64", "x86_64"):
        return BUILDER_PINS["linux-x64"]
    if system == "Linux" and machine == "aarch64":
        return BUILDER_PINS["linux-arm64"]
    fail(f"Unsupported Tinted builder host: {system}/{machine}. Supported: macos-arm64, linux-x64, linux-arm64.")


def download(url: str, name: str) -> Path:
    """Returns the cached download, fetching it to a temporary name first so a failure leaves no file."""
    target = DOWNLOADS / name
    if target.is_file():
        return target
    DOWNLOADS.mkdir(parents=True, exist_ok=True)
    descriptor, partial = tempfile.mkstemp(dir=DOWNLOADS, prefix=f".{name}.", suffix=".part")
    try:
        with os.fdopen(descriptor, "wb") as output, urllib.request.urlopen(url, timeout=DOWNLOAD_TIMEOUT_SECONDS) as response:
            shutil.copyfileobj(response, output)
        os.replace(partial, target)
    except OSError as error:
        fail(f"Cannot download {url}: {error}")
    finally:
        Path(partial).unlink(missing_ok=True)
    return target


def file_sha256(path: Path) -> str:
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def extract(archive: Path, destination: Path, rename: Callable[[str], str | None]) -> None:
    """Extracts into a fresh directory the regular files that `rename` maps to a relative path."""
    shutil.rmtree(destination, ignore_errors=True)
    destination.mkdir(parents=True)
    with tarfile.open(archive, "r:gz") as tar:
        members = []
        for member in tar:
            name = rename(member.name) if member.isreg() else None
            if name:
                members.append(member.replace(name=name, deep=False))
        tar.extractall(destination, members=members, filter="data")


def setup_builder() -> Path:
    target, expected = builder_pin()
    archive = download(
        f"https://github.com/tinted-theming/tinted-builder-rust/releases/download/v{BUILDER_VERSION}/tinted-builder-rust-{target}.tar.gz",
        f"tinted-builder-rust-{BUILDER_VERSION}-{target}.tar.gz",
    )
    actual = file_sha256(archive)
    if actual != expected:
        archive.unlink()
        fail(f"Tinted builder SHA-256 mismatch: expected {expected}, actual {actual}")
    directory = TINTED / "builder" / f"v{BUILDER_VERSION}" / target
    extract(archive, directory, lambda name: name)
    found = sorted(path for path in directory.rglob("tinted-builder-rust") if path.is_file())
    if len(found) != 1:
        fail(f"Expected exactly one tinted-builder-rust under {directory}; found: {[str(path) for path in found]}")
    binary = found[0]
    binary.chmod(binary.stat().st_mode | stat.S_IXUSR)
    if not os.access(binary, os.X_OK):
        fail(f"Cannot make Tinted builder executable: {binary}")
    return binary


def corpus_path(name: str) -> str | None:
    """Keeps */base16/**, */base24/** and */LICENSE, without the archive's top-level directory."""
    parts = name.split("/")
    if (len(parts) > 2 and parts[1] in ("base16", "base24")) or parts[1:] == ["LICENSE"]:
        return "/".join(parts[1:])
    return None


def manifest_sha256(directory: Path) -> str:
    """Hashes one `path\\tsha256\\n` line per file, sorted by unsigned UTF-8 bytes."""
    entries = sorted(
        (path.relative_to(directory).as_posix().encode("utf-8"), path) for path in directory.rglob("*") if path.is_file()
    )
    manifest = b"".join(relative + b"\t" + file_sha256(path).encode("ascii") + b"\n" for relative, path in entries)
    return hashlib.sha256(manifest).hexdigest()


def setup_corpus() -> Path:
    archive = download(
        f"https://codeload.github.com/tinted-theming/schemes/tar.gz/{SCHEMES_COMMIT}",
        f"schemes-{SCHEMES_COMMIT}.tar.gz",
    )
    corpus = TINTED / "corpus" / SCHEMES_COMMIT
    try:
        extract(archive, corpus, corpus_path)
        actual = manifest_sha256(corpus)
    except Exception as error:
        shutil.rmtree(corpus, ignore_errors=True)
        archive.unlink(missing_ok=True)
        fail(f"Cannot extract the Tinted corpus {archive}: {error}")
    if actual != CORPUS_CONTENT_SHA256:
        shutil.rmtree(corpus, ignore_errors=True)
        archive.unlink(missing_ok=True)
        fail(f"Tinted corpus content SHA-256 mismatch: expected {CORPUS_CONTENT_SHA256}, actual {actual}")
    return corpus


def check() -> int:
    binary = setup_builder()
    corpus = setup_corpus()
    work, results = TINTED / "work", TINTED / "results"
    for directory in (work, results):
        shutil.rmtree(directory, ignore_errors=True)
    environment = dict(
        os.environ,
        PB_TINTED_BUILDER=str(binary),
        PB_TINTED_BUILDER_VERSION=BUILDER_VERSION,
        PB_TINTED_CORPUS=str(corpus),
        PB_TINTED_WORK=str(work),
        PB_TINTED_RESULTS=str(results),
    )
    command = [
        "npm", "run", "test", "--", "--config", "src/__tests__/tinted/vitest.tinted.config.ts",
        "--reporter=default", "--reporter=json", "--outputFile.json=build/tinted/results/vitest-report.json",
    ]
    return subprocess.run(command, cwd=FRONTEND, env=environment).returncode


def main() -> None:
    mode = sys.argv[1] if len(sys.argv) == 2 else None
    if mode == "corpus":
        # The directory PLAINBASE_TEST_TINTED_CORPUS names; the Rust tests append the commit.
        print(setup_corpus().parent)
    elif mode == "check":
        sys.exit(check())
    else:
        fail("Usage: tinted_setup.py corpus|check")


if __name__ == "__main__":
    main()
