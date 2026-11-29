#!/usr/bin/env bash
# Server home selection through an absolute launcher. No inherited HOME or DATA_DIR.
# Usage: scripts/ci/server-home-smoke.sh /absolute/path/to/plainbase
# JVM distribution launcher: export JAVA_HOME to the intended JDK before invoking this hermetic script.
set -euo pipefail
BIN=${1:?absolute launcher path required}
case "$BIN" in
  /*) ;;
  *) echo 'launcher must be absolute' >&2
     exit 1 ;;
esac
[ -x "$BIN" ] || { echo 'launcher must be executable' >&2; exit 1; }

tmp=""
temp_parent=""
CHILD_PID=""
invocation_cwd=""
stop_child() {
  if [ -n "$CHILD_PID" ]; then
    kill "$CHILD_PID" 2>/dev/null || true
    for _ in $(seq 1 50); do
      kill -0 "$CHILD_PID" 2>/dev/null || break
      sleep 0.1
    done
    kill -9 "$CHILD_PID" 2>/dev/null || true
    wait "$CHILD_PID" 2>/dev/null || true
    CHILD_PID=""
  fi
}
cleanup() {
  stop_child
  # tmp is assigned only from our mktemp call. Also require its exact owned template and entry kind.
  case "$tmp" in
    "$temp_parent"/plainbase-server-home-smoke.????????)
      if [ -d "$tmp" ]; then
        if [ ! -L "$tmp" ]; then
          rm -rf -- "$tmp"
        fi
      fi
      ;;
  esac
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
temp_parent=$(
  cd "${TMPDIR:-/tmp}" || exit 1
  pwd -P
)
tmp=$(mktemp -d "$temp_parent/plainbase-server-home-smoke.XXXXXXXX")
fail() { echo "FAIL: $1" >&2; exit 1; }

# An owned process and bounded polling avoid platform-specific timeout dependencies.
run_cli() {
  local expected=$1
  shift
  (
    cd "${invocation_cwd:-$tmp/cwd}"
    exec env -i PATH=/usr/bin:/bin JAVA_HOME="${JAVA_HOME:-}" LANG=C.UTF-8 LC_ALL=C.UTF-8 "$@"
  ) >"$tmp/stdout" 2>"$tmp/stderr" &
  CHILD_PID=$!
  local finished="" code=0
  for _ in $(seq 1 300); do
    if ! kill -0 "$CHILD_PID" 2>/dev/null; then
      finished=1
      break
    fi
    sleep 0.1
  done
  [ "$finished" = 1 ] || fail 'CLI exceeded 30 second deadline'
  wait "$CHILD_PID" || code=$?
  CHILD_PID=""
  if [ "$expected" = probe ]; then
    cli_status=$code
  elif [ "$code" != "$expected" ]; then
    cat "$tmp/stdout" "$tmp/stderr" >&2
    fail "expected exit $expected, got $code"
  fi
}

mkdir -p "$tmp/cwd" "$tmp/home/.plainbase" "$tmp/content" "$tmp/extra"
run_cli probe HOME="$tmp/home" "$BIN" paths --json
config_ext=conf
paths_comparator=expect_paths
if [ "$cli_status" = 0 ] && grep -Fq '/plainbase.toml"' "$tmp/stdout"; then
  config_ext=toml
  paths_comparator=expect_paths_rust
elif [ "$cli_status" = 0 ] && grep -Fq '/plainbase.conf"' "$tmp/stdout"; then
  :
elif [ "$cli_status" = 2 ] && grep -q '^Unknown command: paths (expected: ' "$tmp/stderr"; then
  paths_comparator=""
else
  cat "$tmp/stdout" "$tmp/stderr" >&2
  fail "could not identify launcher config format (paths exit $cli_status)"
fi

state_dir="$tmp/home/.plainbase"
printf 'git.enabled = false\n' >"$state_dir/plainbase.$config_ext"
if [ "$config_ext" = toml ]; then
  extra_path=$(/usr/bin/python3 -c 'import json, sys; sys.stdout.write(json.dumps(sys.argv[1], ensure_ascii=False))' "$tmp/extra")
  printf '[roots.homecheck]\npath = %s\n' "$extra_path" >"$state_dir/roots.toml"
else
  cat >"$state_dir/roots.conf" <<CONF
roots { homecheck { path = "$tmp/extra" } }
CONF
fi
run_cli 0 HOME="$tmp/home" CONTENT_DIR="$tmp/content" "$BIN" root list
grep -Eq "^homecheck .* roots[.]$config_ext([[:space:]]|$)" "$tmp/stdout" || fail "home roots.$config_ext was not selected"
[ ! -e "$tmp/cwd/data" ] || fail 'root list created CWD data'
echo 'ok 1 - home-config root list'

mkdir "$tmp/cwd/data"
printf '/* legacy theme-only state */\n' >"$tmp/cwd/data/custom.css"
run_cli 1 HOME="$tmp/absent-home" CONTENT_DIR="$tmp/content" "$BIN" root add extra "$tmp/extra"
grep -q 'root: .*Legacy state' "$tmp/stderr" || fail 'missing concise legacy diagnostic'
grep -q 'absolute DATA_DIR' "$tmp/stderr" || fail 'missing explicit override remedy'
grep -Fq "$tmp/absent-home/.plainbase" "$tmp/stderr" || fail 'missing proposed path'
[ ! -e "$tmp/absent-home" ] || fail 'legacy refusal created home state'
[ ! -e "$tmp/cwd/data/roots.lock" ] || fail 'legacy refusal acquired roots lock'
[ ! -e "$tmp/cwd/data/plainbase.db" ] || fail 'legacy refusal created database'
echo 'ok 2 - legacy refusal exits 1 without new state'

run_cli 0 DATA_DIR="$state_dir" CONTENT_DIR="$tmp/content" "$BIN" root list
grep -Eq "^homecheck .* roots[.]$config_ext([[:space:]]|$)" "$tmp/stdout" || fail 'explicit DATA_DIR without HOME did not select config'
echo 'ok 3 - explicit override works with HOME absent'
if [ -z "$paths_comparator" ]; then
  echo 'server-home-smoke: all 3 assertions passed'
  exit 0
fi

expect_paths_rust() {
  local selected=$1 source=$2 mode=$3 cwd=$4
  /usr/bin/python3 - "$selected" "$source" "$mode" "$cwd" >"$tmp/expected" <<'PY'
import json
import sys
selected, source, mode, cwd = sys.argv[1:]
frame = {
    "schemaVersion": 1, "kind": "paths",
    "context": {"version": 1, "dataDir": selected, "source": source, "pathMode": mode, "invocationCwd": cwd},
    "configFiles": {"operator": selected + "/plainbase.toml", "managedRoots": selected + "/roots.toml"},
    "configuration": "not_checked", "localAttachProtocol": None,
}
sys.stdout.buffer.write((json.dumps(frame, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8"))
PY
  cmp -s "$tmp/expected" "$tmp/stdout" || fail 'Rust paths schema/UTF-8 bytes differ'
  [ ! -s "$tmp/stderr" ] || fail 'paths success wrote stderr'
}

# Exact UTF-8 bytes, including null/default fields and one LF; the input locale is independent
# of the output encoding contract. This same script is the existing Linux CI hook.
expect_paths() {
  local selected=$1 source=$2 mode=$3 cwd=$4
  /usr/bin/python3 - "$selected" "$source" "$mode" "$cwd" >"$tmp/expected" <<'PY'
import json
import sys
selected, source, mode, cwd = sys.argv[1:]
frame = {
    "schemaVersion": 1, "kind": "paths",
    "context": {"version": 1, "dataDir": selected, "source": source, "pathMode": mode, "invocationCwd": cwd},
    "configFiles": {"operator": selected + "/plainbase.conf", "managedRoots": selected + "/roots.conf",
                    "managedRootsBackup": selected + "/roots.conf.bak"},
    "configuration": "not_checked", "localAttachProtocol": None,
}
sys.stdout.buffer.write((json.dumps(frame, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8"))
PY
  cmp -s "$tmp/expected" "$tmp/stdout" || fail 'paths schema/UTF-8 bytes differ'
  [ ! -s "$tmp/stderr" ] || fail 'paths success wrote stderr'
}

mkdir "$tmp/paths-cwd-one" "$tmp/paths-cwd-two ü"
paths_home="$tmp/missing home ü"
for invocation_cwd in "$tmp/paths-cwd-one" "$tmp/paths-cwd-two ü"; do
  run_cli 0 HOME="$paths_home" "$BIN" paths --json
  "$paths_comparator" "$paths_home/.plainbase" home_env implicit_home "$invocation_cwd"
  [ ! -e "$paths_home" ] || fail 'paths created fresh home'
  [ ! -e "$invocation_cwd/data" ] || fail 'paths created CWD state'
done
echo 'ok 4 - paths exact Unicode UTF-8 schema, two CWDs, fresh home not created'

invocation_cwd="$tmp/paths-cwd-two ü"
printf 'secret-malformed = {\n' >"$state_dir/plainbase.$config_ext"
run_cli 0 DATA_DIR="$state_dir" "$BIN" paths --json
"$paths_comparator" "$state_dir" data_dir_env explicit "$invocation_cwd"
grep -q 'secret-malformed' "$state_dir/plainbase.$config_ext" || fail 'paths changed config'
echo 'ok 5 - paths explicit override ignores malformed config with HOME absent'

invocation_cwd="$tmp/paths-cwd-two ü"
mkdir "$invocation_cwd/data"
printf '/* durable legacy */\n' >"$invocation_cwd/data/custom.css"
run_cli 1 HOME="$paths_home" "$BIN" paths --json
[ ! -s "$tmp/stdout" ] || fail 'paths legacy refusal published JSON'
grep -q '^paths: Legacy state' "$tmp/stderr" || fail 'paths omitted legacy refusal'
[ ! -e "$paths_home" ] || fail 'paths refusal created fresh home'
echo 'ok 6 - paths legacy refusal precedes publication and creates no state'
echo 'server-home-smoke: all 6 assertions passed'
