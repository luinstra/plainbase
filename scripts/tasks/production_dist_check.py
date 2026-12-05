#!/usr/bin/env python3
"""Tests the production frontend bundle and smokes the release executable built by rust:release."""

from __future__ import annotations

import sys

if sys.version_info < (3, 11, 4):
    sys.exit(f"Plainbase build tasks need Python 3.11.4 or newer; found {sys.version.split()[0]}.")

import os
import subprocess

import cargo
import release_binary

# Ignored by default because they need the production bundle; each must run and pass on its own.
TESTS = {
    "frontend_bundle": [
        "every_top_level_bundle_entry_that_could_name_a_root_is_a_reserved_segment",
        "the_bundles_assets_is_flat_every_entry_is_a_dotted_regular_file_so_none_can_name_a_root",
        "the_app_stylesheets_carry_no_palette_declarations",
        "h2_the_frontend_bundle_ledger_and_the_served_tree_name_exactly_the_same_top_level_entries",
        "_plainbase_holds_exactly_the_two_non_empty_regular_fallback_resources",
        "every_frontend_bundle_directories_entry_is_flat_its_route_matches_exactly_one_path_segment",
    ],
    "shell_script_hash_native": ["embedded_bootstrap_hash_matches_body_bytes"],
    "shell_security_headers": [
        "the_inline_bootstrap_ends_before_the_first_stylesheet_in_the_bundled_shell",
        "the_bundled_shell_links_the_app_stylesheet_then_generic_the_selected_definitions_and_the_custom_override",
        "the_inline_script_extractor_fails_closed_on_0_and_on_2_inline_scripts_and_yields_one_hash_for_the_real_shell",
    ],
}


def main() -> None:
    for suite, names in TESTS.items():
        for name in names:
            result = cargo.run(
                "production",
                ["test", "--release", "-p", "plainbase-testkit", "--test", suite, name, "--", "--ignored", "--exact"],
                capture=True,
            )
            print(result.stdout.rstrip(), flush=True)
            cargo.check(result)
            if not any(line.startswith("test result: ok. 1 passed; 0 failed;") for line in result.stdout.splitlines()):
                cargo.fail(f"Cargo test {suite}::{name} did not pass exactly one test")
    command = [
        sys.executable, str(cargo.ROOT / "scripts" / "ci" / "rust-release-smoke.py"),
        str(release_binary.binary_path()), str(cargo.DISTS["production"]),
    ]
    version = os.environ.get("PLAINBASE_RELEASE_VERSION")
    if version:
        command += ["--expected-version", version]
    smoke = subprocess.run(command, cwd=cargo.WORKSPACE)
    if smoke.returncode != 0:
        cargo.fail(f"Release executable smoke failed with exit {smoke.returncode}", smoke.returncode)


if __name__ == "__main__":
    main()
