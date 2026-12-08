#!/usr/bin/env bash
# Measures the median time from launching the Rust release to the first /healthz 200 over five fresh boots.
# Run from the repo root after mise run rust:release.
# Usage: native-startup-bound.sh [executable] [port (default 8082)] [budget-ms (default 1000)]
set -euo pipefail

for cmd in curl perl; do
  command -v "$cmd" >/dev/null 2>&1 || { echo "missing required tool: $cmd" >&2; exit 1; }
done

BIN=${1:-./server-rs/target/release/plainbase}
[ -x "$BIN" ] || { echo "launcher not found or not executable: '$BIN'" >&2; exit 1; }
PORT=${2:-8082}
BUDGET=${3:-1000}
BASE="http://127.0.0.1:$PORT"

tmp=$(mktemp -d)
SERVER_PID=""
stop() {
  [ -n "$SERVER_PID" ] || return 0
  kill "$SERVER_PID" 2>/dev/null || true
  wait "$SERVER_PID" 2>/dev/null || true
  SERVER_PID=""
}
cleanup() {
  stop
  rm -rf "$tmp"
}
trap cleanup EXIT

# A disposable empty corpus keeps checkout Git history and corpus indexing out of the sample.
mkdir -p "$tmp/content"

export CONTENT_DIR="$tmp/content"
export PLAINBASE_HOST=127.0.0.1
export PLAINBASE_PORT="$PORT"
# Public mode refuses an empty index, so an inherited switch would abort every boot.
unset PLAINBASE_PUBLIC

# Millisecond clock portable across ubuntu-CI and macOS dev machines (macOS date has no %N and
# macOS bash is 3.2, so no $EPOCHREALTIME).
now_ms() { perl -MTime::HiRes=time -e 'printf "%d", time()*1000'; }

runs=()
for i in 1 2 3 4 5; do
  rm -rf "$tmp/data"
  mkdir -p "$tmp/data"
  export DATA_DIR="$tmp/data"

  t0=$(now_ms)
  PLAINBASE_LOG_LEVEL=INFO "$BIN" serve >"$tmp/serve.log" 2>&1 &
  SERVER_PID=$!
  deadline=$((t0 + 10000))
  elapsed=""
  while :; do
    # Require this child's bind before accepting health from a reused port.
    if grep -Eq "Responding at http://127[.]0[.]0[.]1:$PORT([^0-9]|$)" "$tmp/serve.log" &&
      curl --max-time 1 -fsS "$BASE/healthz" >/dev/null 2>&1; then
      elapsed=$(($(now_ms) - t0))
      break
    fi
    if ! kill -0 "$SERVER_PID" 2>/dev/null || [ "$(now_ms)" -ge "$deadline" ]; then
      cat "$tmp/serve.log" >&2
      echo "run $i: server exited or did not become healthy within 10 s" >&2
      exit 1
    fi
    sleep 0.02
  done

  # Wait for exit before deleting the state or reusing the port.
  stop
  runs+=("$elapsed")
done

median=$(printf '%s\n' "${runs[@]}" | sort -n | sed -n '3p')
echo "startup-perf: runs ${runs[*]} ms; median $median ms (budget ${BUDGET} ms)"
[ "$median" -lt "$BUDGET" ] || { echo "FAIL: median startup ${median} ms >= budget ${BUDGET} ms" >&2; exit 1; }
