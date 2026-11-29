#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 || ( $1 != amd64 && $1 != arm64 ) ]]; then
  printf 'Usage: %s {amd64|arm64}\n' "${0##*/}" >&2
  exit 2
fi

CDPATH='' cd -P -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
rust_version=$(sed -nE 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"([^"]*)"[[:space:]]*(#.*)?$/\1/p' \
  server-rs/rust-toolchain.toml)
if [[ ! $rust_version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  printf 'Expected a numeric Rust release channel in server-rs/rust-toolchain.toml\n' >&2
  exit 1
fi

./gradlew :frontend:npmBuild --console=plain

dist_dir="$PWD/dist/docker"
mkdir -p -- "$dist_dir"
output_dir=$(mktemp -d "$dist_dir/.stage.XXXXXXXX")
trap 'rm -rf -- "$output_dir"' EXIT

# Match host ownership on Linux so the build can write to the private output directory.
docker run --rm \
  --platform "linux/$1" \
  --user "$(id -u):$(id -g)" \
  --volume "$PWD:/checkout:ro" \
  --volume "$output_dir:/out" \
  --workdir /checkout/server-rs \
  --env CARGO_TARGET_DIR=/tmp/plainbase-target \
  --env CFLAGS=-ffp-contract=off \
  --env PLAINBASE_FRONTEND_DIST=/checkout/frontend/dist \
  "rust:${rust_version}-bookworm" bash -euc '
    cargo +"$1" build --locked --release --package plainbase-cli
    cp "$CARGO_TARGET_DIR/release/plainbase" /out/plainbase
  ' bash "$rust_version"

if [[ ! -f "$output_dir/plainbase" || ! -x "$output_dir/plainbase" ]]; then
  printf 'Rust build did not produce an executable plainbase binary\n' >&2
  exit 1
fi

# A same-filesystem rename leaves any previously staged binary intact until this build succeeds.
mv -f -- "$output_dir/plainbase" "$dist_dir/"
printf 'Staged dist/docker/plainbase for linux/%s\n' "$1"
