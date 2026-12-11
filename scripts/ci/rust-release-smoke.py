#!/usr/bin/env python3
"""Exercise the Rust release executable with private state and the production SPA."""

from __future__ import annotations

import argparse
import http.client
import json
import logging
import os
import re
import signal
import subprocess
import tempfile
import time
import tomllib
from contextlib import closing
from pathlib import Path
from types import FrameType

logger = logging.getLogger(__name__)


def wait_for_port(server: subprocess.Popen[bytes], log_path: Path) -> int:
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if (exit_code := server.poll()) is not None:
            raise RuntimeError(f"server exited with status {exit_code}")
        if match := re.search(rb"Responding at http://127\.0\.0\.1:([1-9][0-9]*)\b", log_path.read_bytes()):
            return int(match[1])
        time.sleep(0.1)
    raise RuntimeError("server did not report its listen address within 30 seconds")


def request(
    port: int,
    path: str,
    body: bytes | None = None,
    *,
    method: str | None = None,
    headers: dict[str, str] | None = None,
) -> tuple[int, str | None, bytes]:
    if method is None:
        method = "GET" if body is None else "POST"
    if headers is None:
        headers = {} if body is None else {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
        }
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=5)) as connection:
        connection.request(method, path, body=body, headers=headers)
        with connection.getresponse() as response:
            return response.status, response.getheader("Content-Type"), response.read()


def smoke(binary: Path, frontend_dist: Path, directory: Path, expected_version: str) -> None:
    log_path = directory / "serve.log"
    content = directory / "content"
    home = directory / "home"
    step = "prepare disposable state"
    try:
        content.mkdir()
        home.mkdir()
        (content / "index.md").write_text("# Production dist smoke\n", encoding="utf-8")
        env = {
            "PATH": os.environ.get("PATH", os.defpath),
            "HOME": str(home),
            "CONTENT_DIR": str(content),
            "DATA_DIR": str(directory / "state"),
            "PLAINBASE_HOST": "127.0.0.1",
            "PLAINBASE_PORT": "0",
            "PLAINBASE_LOG_LEVEL": "INFO",
        }

        step = "start plainbase serve"
        with log_path.open("wb") as log, subprocess.Popen(
            [binary, "serve"], cwd=directory, env=env, stdout=log, stderr=subprocess.STDOUT,
        ) as server:
            try:
                port = wait_for_port(server, log_path)

                step = "GET /healthz"
                status, _, payload = request(port, "/healthz")
                if status != 200:
                    raise RuntimeError(f"expected HTTP 200, got {status}")
                health = json.loads(payload)
                if not isinstance(health, dict) or health.get("status") != "ok" or health.get("version") != expected_version:
                    raise RuntimeError(f"expected status ok and version {expected_version}, got {health!r}")

                step = "GET /docs/index (production SPA)"
                status, content_type, html = request(port, "/docs/index")
                if status != 200 or (content_type or "").split(";")[0].strip() != "text/html":
                    raise RuntimeError(f"expected HTTP 200 and text/html, got {status} and {content_type!r}")
                module = re.search(rb'<script\b[^>]*\ssrc="(/assets/[A-Za-z0-9_.-]+\.js)"', (frontend_dist / "index.html").read_bytes())
                if module is None or b'<div id="root"></div>' not in html or module[0] not in html:
                    raise RuntimeError("SPA shell is missing the mount element or production script reference")

                script_path = module[1].decode("ascii")
                step = f"GET {script_path} (production SPA module)"
                status, content_type, script = request(port, script_path)
                media_type = (content_type or "").partition(";")[0].strip().lower()
                if status != 200 or media_type not in {
                    "text/javascript", "application/javascript", "text/ecmascript", "application/ecmascript",
                }:
                    raise RuntimeError(f"expected HTTP 200 and JavaScript, got {status} and {content_type!r}")
                if not script or script != (frontend_dist / script_path.lstrip("/")).read_bytes():
                    raise RuntimeError("expected nonempty bytes matching the production script")

                step = "POST /api/v1/mcp tools/list without a token"
                status, _, _ = request(port, "/api/v1/mcp", b'{"jsonrpc":"2.0","id":1,"method":"tools/list"}')
                if status != 401:
                    raise RuntimeError(f"expected HTTP 401, got {status}")

                step = "check the data directory lock with admin list-tokens"
                locked = subprocess.run(
                    [binary, "admin", "list-tokens"],
                    cwd=directory,
                    env=env,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.PIPE,
                    timeout=15,
                )
                if locked.returncode != 1 or b"admin list-tokens: a Plainbase server is holding " not in locked.stderr:
                    diagnostic = locked.stderr.decode(errors="replace").strip()
                    raise RuntimeError(f"expected a lock-held refusal, got exit {locked.returncode} and stderr {diagnostic!r}")

                step = "SIGTERM and wait for exit 143"
                server.terminate()
                exit_code = server.wait(timeout=15)
                if exit_code != 143:
                    raise RuntimeError(f"expected exit 143, got {exit_code}")
            finally:
                if server.poll() is None:
                    server.kill()

        step = "reacquire the data directory lock with admin mint-token"
        subprocess.run(
            [binary, "admin", "mint-token", "production-dist-smoke"],
            cwd=directory,
            env=env,
            stdout=subprocess.DEVNULL,
            timeout=15,
            check=True,
        )
    except (OSError, RuntimeError, ValueError, http.client.HTTPException, subprocess.SubprocessError) as failure:
        logger.error("%s failed: %s", step, failure)
        if log_path.is_file():
            logger.error("Server log:\n%s", log_path.read_text(encoding="utf-8", errors="replace").rstrip())
        raise SystemExit(1) from None


def public_http_failures(port: int, markdown: str) -> list[str]:
    page_path = "/api/v1/pages/by-path/docs/index"
    tree_path = "/api/v1/tree"
    probes = [
        ("POST", "/api/v1/mcp", b'{"jsonrpc":"2.0","id":1,"method":"tools/list"}', None, 404),
        ("PUT", "/api/v1/pages/by-path?ID=11111111-1111-4111-8111-111111111111", None, None, 404),
        ("GET", tree_path, None, {"Cookie": "pb_session=%zz"}, 200),
        ("GET", "/healthz", None, None, 200),
        ("GET", "/docs/index", None, None, 200),
        ("GET", page_path, None, None, 200),
        ("GET", "/api/v1/session", None, None, 404),
    ]
    responses = {
        path: request(port, path, body, method=method, headers=headers)
        for method, path, body, headers, _ in probes
    }
    statuses = [status for status, _, _ in responses.values()]
    expected_statuses = [expected for _, _, _, _, expected in probes]
    failures = []
    if statuses != expected_statuses:
        rows = [
            f"{method} {path}: expected {expected}, got {actual}"
            for (method, path, _, _, expected), actual in zip(probes, statuses, strict=True)
        ]
        failures.append("public HTTP statuses:\n" + "\n".join(rows))

    status, _, payload = responses[page_path]
    if status == 200:
        page = json.loads(payload)
        if not isinstance(page, dict) or page.get("markdown") != markdown:
            failures.append(f"GET {page_path}: expected the seeded Markdown, got {page!r}")

    # Probe the flags independently so a malformed-cookie failure cannot hide them.
    status, _, payload = request(port, tree_path)
    if status != 200:
        failures.append(f"GET {tree_path} without a cookie: expected 200, got {status}")
    else:
        tree = json.loads(payload)
        roots = tree.get("roots", []) if isinstance(tree, dict) else []
        root = next((root for root in roots if root.get("root") == "docs"), {})
        if root.get("editable") is not False or root.get("discussionsEnabled") is not False:
            failures.append(
                f"GET {tree_path}: expected editable and discussionsEnabled to be false for docs, "
                f"got editable={root.get('editable')!r}, discussionsEnabled={root.get('discussionsEnabled')!r}"
            )
        public = tree.get("public") if isinstance(tree, dict) else None
        if public is not True:
            failures.append(f"GET {tree_path}: expected public to be true, got {public!r}")
    return failures


def public_smoke(binary: Path, temporary: Path) -> None:
    failures = []
    markdown = "# Production dist smoke\n"
    for seeded in (True, False):
        directory = temporary / ("seeded" if seeded else "empty")
        log_path = directory / "serve.log"
        content = directory / "content"
        home = directory / "home"
        try:
            content.mkdir(parents=True)
            home.mkdir()
            if seeded:
                (content / "index.md").write_text(markdown, encoding="utf-8")
            env = {
                "PATH": os.environ.get("PATH", os.defpath),
                "HOME": str(home),
                "CONTENT_DIR": str(content),
                "DATA_DIR": str(directory / "state"),
                "PLAINBASE_HOST": "127.0.0.1",
                "PLAINBASE_PORT": "0",
                "PLAINBASE_LOG_LEVEL": "INFO",
                "PLAINBASE_PUBLIC": "1",
            }
            with log_path.open("wb") as log, subprocess.Popen(
                [binary, "serve"], cwd=directory, env=env, stdout=log, stderr=subprocess.STDOUT,
            ) as server:
                try:
                    if seeded:
                        port = wait_for_port(server, log_path)
                        failures.extend(public_http_failures(port, markdown))
                        server.terminate()
                        exit_code = server.wait(timeout=15)
                        if exit_code != 143:
                            failures.append(f"public SIGTERM: expected exit 143, got {exit_code}")
                    else:
                        try:
                            exit_code = server.wait(timeout=30)
                        except subprocess.TimeoutExpired:
                            exit_code = None
                        output = log_path.read_text(encoding="utf-8", errors="replace")
                        if not exit_code or "empty index" not in output or "Responding at" in output:
                            outcome = "still running after 30 seconds" if exit_code is None else f"exit {exit_code}"
                            failures.append(f"public empty content: expected refusal, got {outcome}\n{output.rstrip()}")
                finally:
                    if server.poll() is None:
                        server.kill()
        except (OSError, RuntimeError, ValueError, http.client.HTTPException, subprocess.SubprocessError) as failure:
            output = log_path.read_text(encoding="utf-8", errors="replace").rstrip() if log_path.is_file() else ""
            failures.append(f"public {directory.name} launch failed: {failure}\n{output}")

    if failures:
        for failure in failures:
            logger.error("%s", failure)
        raise SystemExit(1)


def terminate(signum: int, _frame: FrameType | None) -> None:
    raise SystemExit(128 + signum)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("frontend_dist", type=Path)
    parser.add_argument("--expected-version", help="version expected from /healthz (default: Rust workspace version)")
    args = parser.parse_args()
    expected_version = args.expected_version
    if expected_version is None:
        manifest = Path(__file__).resolve().parents[2] / "server-rs" / "Cargo.toml"
        with manifest.open("rb") as cargo_toml:
            expected_version = tomllib.load(cargo_toml)["workspace"]["package"]["version"]
    logging.basicConfig(level=logging.INFO, format="%(message)s")
    signal.signal(signal.SIGTERM, terminate)
    with tempfile.TemporaryDirectory(prefix="plainbase-rust-release-smoke-") as temporary:
        smoke(args.binary.resolve(), args.frontend_dist.resolve(), Path(temporary), expected_version)
    logger.info("Release smoke passed.")
    with tempfile.TemporaryDirectory(prefix="plainbase-rust-release-public-smoke-") as temporary:
        public_smoke(args.binary.resolve(), Path(temporary))
    logger.info("Public release smoke passed.")


if __name__ == "__main__":
    main()
